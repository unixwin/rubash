//! Restricted-shell checks, `lastpipe`, and stage-0 stdin/alias materialization.

use super::*;

impl Executor {
    pub(in crate::executor) fn restricted_command_error(
        &self,
        command: &CommandNode,
        name: &str,
    ) -> Option<String> {
        if !self.shell_state.env_vars.shell_option_enabled("restricted") {
            return None;
        }
        let slash = |value: &str| value.contains('/') || value.contains('\\');
        if slash(name) {
            return Some(format!(
                "{}{}: restricted: cannot specify `/' in command names\n",
                self.diagnostic_prefix(),
                name
            ));
        }
        if name == "cd" {
            // GNU builtins/cd.def:267-274 refuses any cd in a restricted
            // shell: sh_restricted(NULL) -> "cd: restricted".
            return Some(format!(
                "{}{}: restricted\n",
                self.diagnostic_prefix(),
                name
            ));
        }
        if name == "exec" {
            // GNU builtins/exec.def:118-145: bare `exec` (redirects only)
            // still succeeds in a restricted shell; an operand triggers
            // sh_restricted(NULL) -> "exec: restricted".
            if command.words.len() > 1 {
                return Some(format!(
                    "{}{}: restricted\n",
                    self.diagnostic_prefix(),
                    name
                ));
            }
        }
        if matches!(name, "." | "source") {
            // GNU builtins/source.def:148-155 refuses when the filename
            // operand contains a slash: sh_restricted(filename) ->
            // ".: <filename>: restricted".
            if let Some(operand) = command.words.get(1) {
                let filename = self.expand_word(operand);
                if slash(&filename) {
                    return Some(format!(
                        "{}{}: {}: restricted\n",
                        self.diagnostic_prefix(),
                        name,
                        filename
                    ));
                }
            }
        }
        if name == "command" {
            // #804 gap 13: GNU strips the `command` prefix at
            // execute_simple_command (CMD_COMMAND_BUILTIN pseudo-reserved
            // prefix, execute_cmd.c) and dispatches the operand as the
            // command, so the RESTRICTED_SHELL '/' scan at
            // execute_disk_command (execute_cmd.c:5789) fires on the FIRST
            // operand word — `command /bin/echo` reports
            // "/bin/echo: restricted: cannot specify `/' in command names".
            // Option forms mirror command_builtin's own option loop
            // (command.def:68-103 + internal_getopt): `-p` in OPTION
            // position is refused before anything else (sh_restricted("-p")
            // — `command echo -p` treats the `-p` as echo's argument and
            // runs it), `-v`/`-V` take the describe path that returns
            // before any execution (command.def:104-118) so their operands
            // are not checked, `--` ends the option list, and any other
            // option is a usage error at the builtin that never reaches
            // execution either.
            let mut option_scan = true;
            let mut verbose = false;
            let mut operand: Option<String> = None;
            for word in command.words.iter().skip(1) {
                let value = self.expand_word(word);
                if option_scan {
                    match value.as_str() {
                        "--" => {
                            option_scan = false;
                            continue;
                        }
                        "-p" => {
                            return Some(format!(
                                "{}command: -p: restricted\n",
                                self.diagnostic_prefix()
                            ));
                        }
                        "-v" | "-V" => {
                            verbose = true;
                            continue;
                        }
                        other if other.starts_with('-') && other.len() > 1 => continue,
                        _ => {}
                    }
                }
                operand = Some(value);
                break;
            }
            if !verbose {
                if let Some(operand) = operand {
                    if slash(&operand) {
                        return Some(format!(
                            "{}{}: restricted: cannot specify `/' in command names\n",
                            self.diagnostic_prefix(),
                            operand
                        ));
                    }
                }
            }
        }
        for redirect in &command.redirects {
            // #804 gaps 11/12: GNU refuses the redirection DIRECTION, not a
            // slash in the target (command.h:57 WRITE_REDIRECT over
            // redir.c:919). The exact post-expansion resolution lives in the
            // apply-time gate (reject_invalid_redirects, this file's stage
            // sites run it right after this scan); the scan here decides the
            // plain file directions and the dup words that are ALREADY
            // decidable on the raw text (`>& out.txt`), so a refused member
            // still diverts the concurrent fast paths to the sequential
            // executor instead of spawning with the write wired natively.
            // Read-only input stays allowed.
            if !is_restricted_write_redirect(&redirect.kind)
                && !is_raw_err_and_out_redirect(redirect)
            {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            let filename = target.strip_prefix('&').unwrap_or(&target);
            return Some(format!(
                "{}{}: restricted: cannot redirect output\n",
                self.error_prefix(),
                filename
            ));
        }
        None
    }

    pub(in crate::executor::pipeline_exec) fn lastpipe_enabled(&self) -> bool {
        // GNU: lastpipe takes effect only when job control is not active
        // (execute_cmd.c execute_pipeline / shopt.def lastpipe: the last
        // element runs in the current shell "if job control is not active";
        // under `set -m` every element forks, so a variable set by the last
        // element never reaches the parent). Gate on the monitor option so
        // `set -m; shopt -s lastpipe` stays inert (rubash#1476).
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "lastpipe")
            && !self.shell_state.env_vars.shell_option_enabled("monitor")
    }

    /// rubash#1873: whether pipeline element 0's stdin is the shell's
    /// CURRENT fd 0 rather than a payload the stage machinery computes.
    /// GNU execute_pipeline (execute_cmd.c:2620) starts prev at pipe_in
    /// — NO_PIPE unless the enclosing context itself piped into this
    /// pipeline — and do_piping (execute_cmd.c:6375) replaces fd 0 only
    /// when pipe_in != NO_PIPE, so the first element is forked with the
    /// shell's own fd 0, whatever it designates. The element qualifies
    /// when it carries no fd-0 binding of its own (no `<`/`<<`/`<<<`/
    /// `<&` winner and no legacy redirect/heredoc fields) and fd 0 is a
    /// live descriptor: the inherited process stdin, or a file
    /// description an `exec < file` / compound bind installed. For such
    /// an element there is NO payload: the string channel declines the
    /// inherited handle by design (stdin_string_for_command serves
    /// redirects, virtual endpoints, file endpoints and the
    /// FUNCTION_STDIN mirror — never the process stdin), and slurping a
    /// file endpoint through open_fd_read_endpoint_stream's shared-offset
    /// dup would drain the very descriptor the element must read. The stage
    /// machinery therefore keeps the FUNCTION_STDIN mirror ABSENT (the
    /// #761 streaming treatment) and the element's readers use the
    /// fd-table transports, whose offsets are the descriptor's own — a
    /// stage that reads one line leaves the next for the shell, exactly
    /// GNU's shared open file description. An ambient FUNCTION_STDIN
    /// mirror still wins over the inherited endpoint (in that state the
    /// mirror IS fd 0 and initial_pipeline_input serves its remainder);
    /// a file endpoint wins over the mirror (an `exec` rebind shadows
    /// the ambient buffer, #1102/#1103).
    pub(in crate::executor::pipeline_exec) fn pipeline_stage0_stdin_live(
        &self,
        command: &CommandNode,
    ) -> bool {
        if self.function_stdin_is_command_source(command) {
            return false;
        }
        if crate::executor::shell_options::fd0_stdin_redirect_winner(command).is_some()
            || command.redirect_in.is_some()
            || command.heredoc.is_some()
            || command.heredoc_body.is_some()
            || command.here_string.is_some()
            || command.here_string_carrier.is_some()
            || command
                .heredoc_redirects
                .iter()
                // rubash#3894: a `{var}<<` twin binds an allocated fd,
                // never fd 0 — it is not an fd-0 stdin body.
                .any(|redirect| {
                    redirect.fd_var.is_none() && (redirect.fd.is_none() || redirect.fd == Some(0))
                })
        {
            return false;
        }
        match self.fd_table.entries.get(&0) {
            None => !self.shell_state.env_vars.contains_key(FUNCTION_STDIN),
            Some(entry) => {
                !entry.closed
                    && match entry.read {
                        Some(FdReadEndpoint::InheritedProcessStdin) => {
                            !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
                        }
                        Some(FdReadEndpoint::File(_)) => true,
                        _ => false,
                    }
            }
        }
    }

    /// The shell's own fd 0 for an external element 0 that inherits it, for
    /// the drivers that spawn the members themselves. GNU forks the element
    /// with the shell's descriptors (execute_cmd.c:2620 execute_pipeline), so
    /// both sides share one file offset and only what the element reads is
    /// gone. Reading the file here instead would leave nothing for the next
    /// command of `{ cat f | wc -l; read x; } <in`. None when the element's
    /// input is a payload (`pipeline_stage0_stdin_live` is false), which
    /// `initial_pipeline_input` computes.
    pub(in crate::executor::pipeline_exec) fn stage0_shared_stdin(
        &mut self,
        command: &CommandNode,
    ) -> Result<Option<Stdio>, ExecuteError> {
        if !self.pipeline_stage0_stdin_live(command) {
            return Ok(None);
        }
        self.apply_comsub_stdin_writeback();
        match self.fd_table.read_endpoint(0) {
            Some(FdReadEndpoint::File(file)) => {
                Ok(Some(file.duplicate_redirect_file()?.into_stdio()))
            }
            _ => Ok(Some(Stdio::inherit())),
        }
    }

    /// rubash#5543: true when element 0's winning fd-0 redirect is a plain
    /// file/read-write redirect targeting an existing FIFO (Unix FIFO or
    /// WinuxCmd FIFO marker on Windows). A FIFO open carries rendezvous
    /// semantics — GNU opens a redirect target once inside the element
    /// (redir.c do_redirection_internal). Calling `initial_pipeline_input`
    /// would open and drain the FIFO in the parent, consuming the sole writer
    /// rendezvous before the element's own redirect bind opens it a second
    /// time and deadlocks.
    pub(in crate::executor::pipeline_exec) fn stage0_fd0_redirects_fifo(
        &mut self,
        command: &CommandNode,
    ) -> bool {
        // Inline builtin stages (`echo`/`printf`/`true`/`:`/`false`/`trap`)
        // never bind fd 0 themselves; keep `initial_pipeline_input` active for
        // them so the FIFO is still opened once and a waiting writer finishes.
        if !command.words.is_empty() {
            if let Some(word) = self.expand_stage_first_word(command).into_iter().next() {
                let function_shadows = !(self.posix_mode_enabled()
                    && is_posix_special_builtin(&word))
                    && self
                        .function_name_for_command_word(&word)
                        .is_some_and(|name| !(self.posix_mode_enabled() && name.contains('/')));
                if !function_shadows
                    && self.routes_as_builtin(&word)
                    && matches!(
                        pipeline_stage_slot(&word),
                        Some(
                            PipelineSlot::TrueColon
                                | PipelineSlot::False
                                | PipelineSlot::Echo
                                | PipelineSlot::Printf
                                | PipelineSlot::Trap
                        )
                    )
                {
                    return false;
                }
            }
        }
        let Some((_, redirect)) = self.stage0_fd0_winner(command) else {
            return false;
        };
        if !matches!(
            redirect.kind,
            crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
        ) {
            return false;
        }
        let target = self.expand_redirect_target(redirect);
        if target.is_empty()
            || crate::executor::is_closed_redirect_target(&target)
            || crate::executor::redirect_target_fd(&target).is_some()
            || crate::special_paths::is_net_redirect_target(&target)
        {
            return false;
        }
        let path = self.session_path(crate::executor::path::windows_operand_file_path(
            shell_path_to_windows(&target, &self.shell_state.env_vars),
            &self.shell_state.env_vars,
        ));
        if crate::executor::shell_options::redirect_path_is_fifo(&path) {
            return true;
        }
        #[cfg(unix)]
        {
            let fs_operand = self.redirect_target_filesystem_path(&target);
            if fs_operand.is_relative() && self.anchor_operand_is_fifo(&fs_operand) == Some(true) {
                return true;
            }
        }
        false
    }

    /// Computes the first pipeline element's fd-0 payload. GNU gives every
    /// element the same open file description (execute_cmd.c execute_pipeline):
    /// the shared FUNCTION_STDIN cursor may move only when the element
    /// actually reads. stdin_string_for_command_mut's drain-to-EOF models a
    /// consumer, so the cursor is snapshot/restored here and the real
    /// consumption is folded back by execute_simple_pipeline after the stage
    /// runs (pipeline_stdin_consumed reports subshell/child reads). Returns
    /// the input plus the FUNCTION_STDIN base offset when the buffer was the
    /// source (None for heredoc/redirect/virtual-fd/process-stdin sources,
    /// whose cursors live elsewhere). rubash#2029: when the source was a
    /// stage-0 fd alias (#2003's materialization), it also returns
    /// `(fd, fold_base, pipe_like)` — the materialized endpoint and the RAW
    /// byte offset the stage's measured consumption adds onto (0 for a
    /// replaced handle-backed endpoint, the restored cursor for a buffered
    /// one), plus whether the pre-materialization source was pipe-like: a
    /// regular-file (coproc pipe read end aside) dup keeps GNU head's
    /// seek-back-to-printed-boundary consumption, a Text/ProcessSubstitution
    /// source models an unseekable stream whose first block read drains it.
    /// `stage0_heredoc_death` receives `Some(N)` when the stage's stdin
    /// bodies latched a funsub `exit` inside the fork emulation — the
    /// element died during do_redirections (execute_cmd.c:5522) before
    /// it ran, so the stage contributes status N and no stream (the
    /// sequential stage loop owns the verdict; the concurrent drivers
    /// decline on it).
    pub(in crate::executor::pipeline_exec) fn initial_pipeline_input(
        &mut self,
        command: &CommandNode,
        stage0_heredoc_death: &mut Option<i32>,
    ) -> (String, Option<usize>, Option<(u32, usize, bool)>) {
        self.apply_comsub_stdin_writeback();
        let base = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let from_function_stdin = self.function_stdin_is_command_source(command);
        // GNU execute_cmd.c execute_pipeline forks every element with the
        // shell's own descriptors: the first element's fd 0 IS the shell's
        // fd 0 (the inherited process stdin when nothing rebound it), and
        // the parent NEVER reads a child's stdin — there is no eager
        // materialization anywhere in GNU. An earlier version slurped the
        // whole inherited stdin here for a name list of utilities
        // (cat/grep/sed/...), which blocked forever on an open pipe
        // (`cat list.txt | while read ...` in a script whose parent stdin
        // stayed piped-open never even reached stage 0) and consumed
        // stdin GNU would leave for later readers. The stage gets the real
        // handle instead: execute_pipeline_stage's stdin_inherit arm for
        // external children, and the builtin readers' own inherited-handle
        // paths (e.g. stream_inherited_cat) — both keyed on fd 0 actually
        // designating the process stdin, not on the command's name.
        // rubash#1564: the heredoc body is expanded HERE, in the parent,
        // to materialize the element's stdin — but in GNU that
        // expansion happens inside the forked element, so its variable
        // side effects (`${var:=word}` in the body) die with the
        // element. Bracket the expansion with the spec snapshot; the
        // produced text keeps the expanded values, the binds do not
        // survive. (The FUNCTION_STDIN_OFFSET bookkeeping below runs
        // after the restore, on the restored table.)
        let saved_input_env = self.snapshot_spec_env(command);
        // rubash#2003: snapshot an fd-alias source before the resolution
        // below drains it (see stage_fd_alias_source). rubash#2502: the
        // snapshot/materialize/fold target is the plan's DELIVERY fd —
        // for a true-dup winner that is the chain's terminal descriptor
        // (the one the resolution actually drains), not the spelling's
        // fd, and for a fresh-open spelling winner there is no delivery
        // at all (see stage0_alias_plan).
        let alias_source = match self.stage0_alias_plan(command) {
            Some(Stage0AliasPlan::Deliver(fd)) => Some(fd),
            _ => None,
        };
        let alias_buffered_offset = alias_source
            .and_then(|fd| self.fd_table.input_snapshot_bytes(fd))
            .map(|(_, offset)| offset);
        // rubash#2763: a pipeline element's stdin bodies expand inside
        // the forked element — do_redirections runs after do_piping in
        // the element's child (execute_cmd.c:2620, execute_cmd.c:5522;
        // the builtin/function asymmetry of a bare command does not
        // exist here because execute_pipeline forks EVERY element). Run
        // the body expansion inside the fork emulation so its
        // side-effect die with the element and, crucially, a funsub
        // `exit` latch surfaces as the ELEMENT's death status rather
        // than lingering on the main shell as a shell abort (the
        // command_execute.rs consumer never sees a pipeline stage).
        let fd0_winner = crate::executor::shell_options::fd0_stdin_redirect_winner(command);
        let bodies_expand_in_element = match fd0_winner {
            Some(crate::parser::RedirectKind::HereDoc)
            | Some(crate::parser::RedirectKind::HereString) => true,
            Some(_) => false,
            None => {
                command.heredoc.is_some()
                    || command.heredoc_body.is_some()
                    || command.here_string.is_some()
                    || command
                        .heredoc_redirects
                        .iter()
                        .any(|redirect| redirect.fd.unwrap_or(0) == 0)
            }
        };
        let resolved = if bodies_expand_in_element {
            let saved_latch = self.current_shell_substitution_exit.take();
            let resolved = self.with_forked_heredoc_expansion(|executor| {
                executor.stdin_string_for_command_mut(command)
            });
            *stage0_heredoc_death = self.current_shell_substitution_exit.take();
            self.current_shell_substitution_exit.set(saved_latch);
            resolved
        } else {
            self.stdin_string_for_command_mut(command)
        };
        self.restore_spec_variables(saved_input_env);
        let mut alias_fold = None;
        if let (Some(fd), Some(payload)) = (alias_source, &resolved) {
            // The pre-materialization kind decides the fold semantics: a
            // seekable regular-file source keeps head's lseek-back
            // consumption (coreutils head.c seeks a regular input back to
            // the last printed byte); every other source — a buffered Text
            // carrier, a procsub stream (both the Text carrier and the
            // `<(...)`-path pipe-reader FileFd that `exec 3< <(...)` binds,
            // spawn_input_process_substitution_child), a coproc read end —
            // models an unseekable pipe whose first block read drains it.
            let pipe_like = match self.fd_table.read_endpoint(fd) {
                Some(FdReadEndpoint::File(file)) => {
                    // Pipe-like only when this FileFd is an input-procsub
                    // pipe reader (spawn_input_process_substitution_child
                    // stamps the `<(…)` carrier as its path). String-prefix
                    // check, NOT Path::starts_with — that one compares
                    // whole components and never matches the carrier
                    // spelling. A plain file stays seekable (prefix fold).
                    file.path.to_string_lossy().starts_with("<(")
                }
                Some(_) => true,
                None => false,
            };
            self.materialize_stage0_alias_source(fd, payload, alias_buffered_offset);
            // rubash#2029: the fold base is the endpoint cursor AFTER the
            // materialization — 0 for a handle-backed source replaced by an
            // in-memory endpoint, the restored pre-resolution offset for a
            // buffered source (whose payload is data[base..]). Raw bytes:
            // the fd-table TextInput cursor indexes the raw data.
            alias_fold = self
                .fd_table
                .input_snapshot_bytes(fd)
                .map(|(_, offset)| (fd, offset, pipe_like));
        }
        let input = resolved.unwrap_or_default();
        if from_function_stdin {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), base.to_string());
            (input, Some(base), alias_fold)
        } else {
            (input, None, alias_fold)
        }
    }

    /// rubash#2502: the element's fd-0 winner redirect, in the two
    /// presentations stage_fd_alias_source searches: an entry of the
    /// command's own redirect list (with its list index), or the
    /// synthesized `redirect_in`. Mirrors stage_fd_alias_source's
    /// search exactly — a heredoc/here-string/close winner, or a
    /// {var} winner, is NOT an alias winner and yields None, as does
    /// the absence of any fd-0 entry.
    fn stage0_fd0_winner<'a>(
        &self,
        command: &'a CommandNode,
    ) -> Option<(usize, &'a crate::parser::Redirect)> {
        let winner = command
            .redirects
            .iter()
            .enumerate()
            .rev()
            .find(|(_, redirect)| {
                redirect.fd.unwrap_or(0) == 0
                    && matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input
                            | crate::parser::RedirectKind::DuplicateInput
                            | crate::parser::RedirectKind::ReadWrite
                            | crate::parser::RedirectKind::CloseInput
                            | crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    )
            });
        match winner {
            Some((position, redirect))
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                ) && redirect.fd_var.is_none() =>
            {
                Some((position, redirect))
            }
            Some(_) => None,
            None => {
                let redirect = command.redirect_in.as_ref().filter(|redirect| {
                    redirect.fd.unwrap_or(0) == 0 && redirect.fd_var.is_none()
                })?;
                // The position the payload resolution adjudicates the
                // synthesized redirect at: the matching list entry when
                // redirect_in is also listed, else past the list end
                // (mirrors stdin_string_for_command's winner_position).
                let target = self.expand_redirect_target(redirect);
                let position = command
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && entry.kind == redirect.kind
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(command.redirects.len());
                Some((position, redirect))
            }
        }
    }

    /// rubash#2502: where stage 0's resolved payload must be DELIVERED
    /// so the stage's descriptor-channel consumers read it exactly
    /// once — GNU's model has no delivery at all: the forked element
    /// applies its own redirections against the shell's descriptors
    /// (execute_cmd.c:2620, :4617), a dup shares the description it
    /// names (redir.c:1193 dup2), and an alias-spelling open opens the
    /// descriptor's target fresh (redir.c:725). Rubash's resolution
    /// drains a descriptor to build the payload, so the materialized
    /// copy must land on the descriptor the stage's re-resolution
    /// actually reads through:
    ///
    /// - A true-dup winner (`<&N` whose in-list chain ends at an
    ///   ambient fd) drains the chain's TERMINAL descriptor — the
    ///   resolution's own effective fd — so the copy and the fold
    ///   belong on the terminal, not on the spelling's fd
    ///   (`cat 3<&6 <&3 | wc -c` drained fd 6 but materialized onto
    ///   fd 3, which no consumer reads: the stage read EOF).
    /// - A dup OF an alias open (rubash#2479) shares the open, not
    ///   the ambient stream: the copy stays on the spelling's fd.
    /// - An alias-spelling winner (`< /dev/fd/N`) whose target
    ///   re-opens fresh never drains the descriptor at all — the
    ///   resolution served a fresh open and the stage re-resolves
    ///   the same way — so there is nothing to deliver and nothing
    ///   to fold (FreshOpen). Materializing anyway replaced the
    ///   descriptor's file endpoint with the payload copy, and the
    ///   next identical command in the same process fell to the
    ///   copy's EOF remainder (`cat < /dev/fd/6 | wc -c` twice
    ///   printed 12, then 0).
    fn stage0_alias_plan(&self, command: &CommandNode) -> Option<Stage0AliasPlan> {
        use crate::executor::external_setup::InListBinding;
        let source = self.stage_fd_alias_source(command)?;
        let (position, winner) = self.stage0_fd0_winner(command)?;
        match winner.kind {
            crate::parser::RedirectKind::DuplicateInput => {
                // The resolution's own adjudication of the dup winner
                // (stdin_string_for_command): the in-list verdict for
                // the winner's target, with the alias-open carve-out.
                let verdict = self.in_list_binding(command, position, source);
                if matches!(verdict, InListBinding::AmbientOf(_))
                    && self.in_list_entry_is_alias_open(command, position, source)
                {
                    return Some(Stage0AliasPlan::Deliver(source));
                }
                match verdict {
                    InListBinding::AmbientOf(terminal) if terminal != source => {
                        Some(Stage0AliasPlan::Deliver(terminal))
                    }
                    _ => Some(Stage0AliasPlan::Deliver(source)),
                }
            }
            crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite => {
                if self.fd_alias_reopen_path(source).is_some() {
                    Some(Stage0AliasPlan::FreshOpen)
                } else {
                    Some(Stage0AliasPlan::Deliver(source))
                }
            }
            _ => Some(Stage0AliasPlan::Deliver(source)),
        }
    }

    /// rubash#2003: the fd that a pipeline element's own fd-0 redirect
    /// aliases (`<&N`, `0<&N`, `< /dev/fd/N` and the other dev-stdio
    /// spellings), when that redirect is the element's fd-0 winner and
    /// its target is decidable without command substitution. Used by
    /// initial_pipeline_input (stage 0's payload materialization) and
    /// by the compound/function stage funnels (binding the stage
    /// clone's fd 0 to the aliased descriptor). GNU
    /// execute_pipeline (execute_cmd.c:2620) forks every element with
    /// the shell's own descriptors and the element applies its own
    /// redirections inside the fork (execute_cmd.c:4617
    /// execute_simple_command -> redir.c do_redirection_internal), so
    /// the element's reads ARE the aliased descriptor's reads, exactly
    /// once. Rubash's stage-0 payload resolution
    /// (stdin_string_for_command_mut) instead serves the alias by
    /// draining the shared descriptor to EOF, while several stage
    /// funnels consume the element's stdin through the descriptor
    /// channel itself — the inline cat arm re-resolving the redirect,
    /// a compound stage binding fd 0 to the endpoint, function and
    /// builtin stages running on clones whose fd tables share the
    /// endpoint, the external spawner materializing it by handle — so
    /// every one of them read EOF from the descriptor the resolution
    /// had just drained and the payload vanished (`exec 3<f; cat <&3 |
    /// wc -l` printed 0; `x=$(cat < <(seq 5) | wc -l)` captured 0).
    /// initial_pipeline_input therefore materializes the aliased fd's
    /// endpoint after resolving the payload (see
    /// materialize_stage0_alias_source), restoring the
    /// single-consumption contract. fd 0 itself is excluded: it is the
    /// element's own slot, owned by the stage machinery.
    pub(in crate::executor) fn stage_fd_alias_source(&self, command: &CommandNode) -> Option<u32> {
        let winner = command.redirects.iter().rev().find(|redirect| {
            redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::HereDoc
                        | crate::parser::RedirectKind::HereString
                )
        });
        let redirect = match winner {
            Some(redirect)
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                ) && redirect.fd_var.is_none() =>
            {
                redirect
            }
            // A heredoc/here-string/close winner IS the fd-0 source;
            // the payload never came from an aliased descriptor.
            Some(_) => return None,
            None => command
                .redirect_in
                .as_ref()
                .filter(|redirect| redirect.fd.unwrap_or(0) == 0 && redirect.fd_var.is_none())?,
        };
        if redirect.target.contains("$(") || redirect.target.contains('`') {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        redirect_target_fd(&target).filter(|fd| *fd != 0)
    }

    /// rubash#2591: whether the fd-0 alias winner
    /// `stage_fd_alias_source` reports is a SPELLED open
    /// (`< /dev/fd/N`, Input/ReadWrite kind) rather than a `<&N` dup
    /// (DuplicateInput). GNU binds the two differently inside the
    /// element's fork: the dup shares the source's open file
    /// description (redir.c:1193 dup2), while the spelling is a
    /// plain open of the magic link (redir.c:725) — a fresh
    /// description at offset 0 for a regular-file target, the
    /// donor's offset unmoved. Mirrors stage_fd_alias_source's
    /// winner search (the redirects list first, then the
    /// synthesized `redirect_in`); only consulted when that search
    ///
    /// rubash#2003: leave the fd that element 0's payload was resolved
    /// from holding that payload as a buffered endpoint, so the stage's
    /// descriptor-channel consumers read the same bytes through the
    /// shared cursor — one consumption, like GNU's dup — instead of
    /// EOF from a drained descriptor. A buffered source only had its
    /// cursor advanced by the resolution's drain, so restoring the
    /// pre-resolution offset undoes it; a handle-backed source (a
    /// regular file, a streamed procsub pipe, a coproc read end) was
    /// read to EOF through the shared handle and cannot be un-read, so
    /// its endpoint is replaced by a buffered one carrying the payload
    /// bytes (the transport encoding round-trips raw bytes by design).
    fn materialize_stage0_alias_source(
        &mut self,
        fd: u32,
        payload: &str,
        buffered_offset: Option<usize>,
    ) {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                if let Some(offset) = buffered_offset {
                    self.fd_table.set_input_offset(fd, offset);
                }
            }
            Some(FdReadEndpoint::File(file)) => {
                let dynamic = self
                    .fd_table
                    .entries
                    .get(&fd)
                    .map(|entry| entry.dynamic)
                    .unwrap_or(false);
                let bytes =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(payload);
                // rubash#2502: the copy remembers the file it was
                // drained from when that file re-opens fresh, so a
                // later alias-spelling open of this slot still opens
                // the file instead of serving the copy's remainder
                // (see FdReadEndpoint::bytes_with_origin).
                let origin = if file.reopens_fresh() {
                    Some(file.path.clone())
                } else {
                    None
                };
                let copy = FdReadEndpoint::bytes_with_origin(bytes, origin);
                // rubash#2502: every other slot holding the SAME open
                // file description (an earlier dup — `exec 7<&6` —
                // shares the Rc) must see the same copy: GNU's dup
                // shares one description (redir.c:1193), so the
                // stage's consumption is the siblings' consumption
                // too. Slots are only replaced, never created — an
                // fd with no ambient entry is an in-list-only binding
                // and dies with its element.
                let siblings: Vec<u32> = self
                    .fd_table
                    .entries
                    .keys()
                    .copied()
                    .filter(|other| *other != fd)
                    .filter(|other| {
                        matches!(self.fd_table.read_endpoint(*other),
                            Some(FdReadEndpoint::File(other_file))
                            if std::rc::Rc::ptr_eq(&other_file, &file))
                    })
                    .collect();
                self.fd_table.open_input(fd, copy.clone(), dynamic);
                for sibling in siblings {
                    let sibling_dynamic = self
                        .fd_table
                        .entries
                        .get(&sibling)
                        .map(|entry| entry.dynamic)
                        .unwrap_or(false);
                    self.fd_table
                        .open_input(sibling, copy.clone(), sibling_dynamic);
                }
            }
            Some(FdReadEndpoint::CoprocStdout { .. }) => {
                let dynamic = self
                    .fd_table
                    .entries
                    .get(&fd)
                    .map(|entry| entry.dynamic)
                    .unwrap_or(false);
                let bytes =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(payload);
                self.fd_table
                    .open_input(fd, FdReadEndpoint::bytes(bytes), dynamic);
            }
            _ => {}
        }
    }

    /// rubash#2029: fold a stage's measured payload consumption back into
    /// the materialized stage-0 fd-alias endpoint. GNU execute_pipeline
    /// (execute_cmd.c:2620) forks every element with the shell's own
    /// descriptors and the element applies `<&N` inside the fork as a dup2
    /// (redir.c:1138 do_redirection_internal case r_duplicating_input ->
    /// dup2 at :1193), so the element's reads advance the SHARED
    /// open-file offset a later `cat <&3` continues from. Rubash
    /// materialized the alias as a buffered endpoint (#2003) and the stage
    /// consumed the payload COPY, so the measured amount must be folded
    /// back here. `base` is the raw endpoint cursor measured when the
    /// payload was snapshotted; `consumed` is the stage report in
    /// transport units (pipeline_stdin_consumed's convention) and is
    /// converted through the payload prefix it names. For a pipe-like
    /// source (`pipe_like`, an unseekable stream behind the alias), the
    /// report models the consumer's block read instead: a reading stage
    /// drained the materialized stream (GNU head's first read(2) takes
    /// everything a procsub-sized pipe holds; coreutils head.c copy_fd),
    /// a non-reading one (`head -n 0`) left it untouched. The fold never
    /// rewinds: a descriptor-channel consumer in the same stage (the
    /// inline cat arm's endpoint drain) already advanced the shared
    /// cursor, and the position after the stage is the FURTHEST any
    /// consumer reached — the same open-file-description semantics the
    /// GNU dup models.
    pub(in crate::executor::pipeline_exec) fn fold_stage0_alias_consumption(
        &mut self,
        fd: u32,
        base: usize,
        consumed: usize,
        pipe_like: bool,
        payload: &str,
    ) {
        let Some((data, current)) = self.fd_table.input_snapshot_bytes(fd) else {
            return;
        };
        let consumed = if pipe_like && consumed > 0 {
            payload.len()
        } else {
            consumed
        };
        // Slice the payload at the consumed transport boundary (char
        // boundary) and convert to raw bytes: the endpoint cursor indexes
        // the raw data, the report counts transport chars.
        let boundary = payload
            .char_indices()
            .nth(consumed)
            .map(|(index, _)| index)
            .unwrap_or(payload.len());
        let consumed_raw =
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&payload[..boundary])
                .len();
        let target = base.saturating_add(consumed_raw).min(data.len());
        if target > current {
            self.fd_table.set_input_offset(fd, target);
        }
    }
}
