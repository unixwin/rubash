use super::*;
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use crate::shell::var_table::VarTable;
use std::hash::BuildHasher;
use std::io::IsTerminal;

use super::external_inner::CpRoot;

impl Executor {
    pub(in crate::executor) fn handle_external_file_builtins(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if !self.emulated_external_backend_active() {
            return Ok(false);
        }
        let name = cmd.words[0].as_str();
        // GNU findcmd.c search_for_command: with PATH unset no external
        // command resolves — and a set PATH holding no such command
        // fails the lookup identically (rubash#1545). The emulations
        // below stand in for PATH binaries, so a slash-free name must
        // fall through to the (failing) lookup instead of executing
        // (rubash#1126). Slash names go straight to execve in GNU and
        // keep working.
        if !name.contains('/') && !name.contains('\\') && self.emulated_external_stands_down(name) {
            return Ok(false);
        }
        // rubash#2836 (r70 slice 5): with the job-control channel live,
        // GNU's cat/sed are real job-controlled children (jobs.c
        // waitchld's WUNTRACED face; execute_cmd.c execute_disk_command
        // forks every external command) — the in-process emulation has
        // no process group to stop, hand the terminal to, or resume with
        // fg/bg, so ^Z either stops the shell itself or (once the shell
        // ignores the stop class) becomes a silent no-op while the
        // emulation keeps reading. Stand down to the real spawn for
        // exactly the channel's lifetime, the same shape as the
        // PrimarySlot::Sleep fast path (command_dispatch_primary.rs,
        // rubash#2398). Only the two stdin-reading emulations stand
        // down: the remaining file builtins (mkdir/touch/chmod/cp/rm/
        // rmdir/mkfifo/tty/pwd/printf) never read stdin and complete
        // before a stop could be observed. The gate is the channel
        // predicate itself, so non-interactive, script and
        // command-substitution routes keep the emulation untouched.
        // rubash#2836 slice 4: the subshell channel counts too — a
        // `(cat)` in a subshell is a real GNU child, so the emulation
        // stands down there as well.
        if cfg!(unix)
            && (self.job_control_channel_active() || self.job_control_channel_active_in_subshell())
            && matches!(name, "cat" | "/bin/cat" | "/usr/bin/cat" | "sed")
        {
            return Ok(false);
        }
        // rubash#3004: the emulations stand in for the PATH binary, and
        // the spawn funnel hands that binary pair-DECODED argv (path.rs
        // decode_bytes; GNU execute_cmd.c:6139 shell_execve passes the
        // raw word bytes). Cooked words are transport text — a user
        // carrier byte rides the raw-byte marker pair (markers.rs
        // storage contract) — so decode the words once here; otherwise
        // a filename operand reaches the filesystem with the pair's
        // UTF-8 bytes as its name (a \x1c name landed on disk under its
        // U+E000-pair spelling, which is also how t9902's fixture
        // creation under the shell under test went wrong). Words with
        // no transport pair pass through uncloned.
        let decoded_cmd;
        let cmd = if cmd
            .words
            .iter()
            .any(|word| crate::executor::markers::contains_decodable_transport(word))
        {
            decoded_cmd = {
                let mut decoded = cmd.clone();
                for word in &mut decoded.words {
                    *word =
                        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(
                            word,
                        );
                }
                decoded
            };
            &decoded_cmd
        } else {
            cmd
        };
        let emulated = matches!(
            name,
            "/bin/pwd"
                | "/usr/bin/pwd"
                | "/bin/printf"
                | "/usr/bin/printf"
                | "mkdir"
                | "touch"
                | "chmod"
                | "cp"
                | "rm"
                | "rmdir"
                | "cat"
                | "/bin/cat"
                | "/usr/bin/cat"
                | "sed"
                | "mkfifo"
                | "tty"
                | "/bin/tty"
                | "/usr/bin/tty"
        );
        // GNU findcmd.c:344 search_for_command — called exactly ONCE per
        // command execution (execute_cmd.c:5808 execute_disk_command) —
        // is the single hash-table interaction an execution produces:
        // either a phash_search hit bump (findcmd.c:365 ->
        // hashlib.c:254 times_found++) or a phash_insert with found=1
        // (findcmd.c:416/423/426 -> hashcmd.c:117). This layer's consult
        // is not an execution: when the emulation declines, the
        // fall-through resolution in external_inner performs that one
        // interaction, so recording here up front double-counted every
        // consult-then-decline run (`sed --version` -> 2 hits, GNU 1;
        // rubash#2518). Record only after this layer has answered.
        //
        // GNU redir.c do_redirections opens every redirection in the
        // forked child before exec: file targets are created/truncated
        // and a failed open kills the command with status 1. The
        // emulations below re-open only their fd 1/2 mirrors when they
        // write, so without this walk an fd>=3 target was never opened
        // at all and a failing one was silently ignored (rubash#1593:
        // `cat 3>f` created nothing, `cat 3>sub/f` ran with rc 0).
        // search_for_command (and with it the hash record above) runs
        // before the fork whose child opens redirections, so the
        // redirect-killed path records too (rubash#2518).
        // rubash#3828: the walk's probe opens each plain-file target
        // once and drops the File — correct only when an emulation arm
        // below actually answers (those bodies re-open their fd 1/2
        // mirrors when they write). A command that falls through to
        // the real exec path gets its redirects from
        // execute_external_inner's own preflight walk; running this
        // walk first creates the target under the umask-stripped mode
        // and the preflight's open then fails EACCES although GNU's
        // single do_redirections open succeeds (redir.c:237). Skip the
        // walk unless an arm will emulate — the literal-file gates
        // inside the pwd/printf arms decline to the real exec path
        // the same way a non-listed name does. The retained variant
        // carries the probe's FileFd to the emulation arm's bind so the
        // entry still opens exactly once (h2).
        let literal_file_declines =
            matches!(
                name,
                "/bin/pwd" | "/usr/bin/pwd" | "/bin/printf" | "/usr/bin/printf"
            ) && crate::executor::path::literal_executable_file(name, &self.shell_state.env_vars);
        if emulated
            && !literal_file_declines
            && self.apply_redirect_setup_side_effects_retained(cmd)?
        {
            self.record_emulated_command_resolution(name, emulated);
            return Ok(true);
        }
        // On Unix, SIGPIPE is SIG_DFL process-wide (rubash#1333); an
        // in-process emulated external stands in for a forked child, so
        // block SIGPIPE across its execution to turn pipe-write death
        // into EPIPE -> exit_code 141 instead of killing the enclosing
        // shell/coproc group (rubash#3475 / rubash#4088).
        self.external_write_diagnosed.set(false);
        let handled = {
            #[cfg(unix)]
            let _sigpipe_guard = crate::signals::sigpipe_block_guard();
            match cmd.words[0].as_str() {
                "/bin/pwd" | "/usr/bin/pwd" => {
                    // Issue #2093 (GNU findcmd.c:383-385): a slash-bearing word
                    // is execve'd verbatim — when the shell path layer
                    // translates this spelling to an existing, executable
                    // literal file, that FILE answers (physical-pwd default,
                    // --help/--version) and the builtin redirect stands down;
                    // with no literal file the redirect stays (the Windows
                    // no-/bin default, docs/builtins.md §4.3). Declining routes
                    // to the real exec path, whose own literal probe resolves
                    // the same file.
                    if crate::executor::path::literal_executable_file(
                        name,
                        &self.shell_state.env_vars,
                    ) {
                        return Ok(false);
                    }
                    let mut pwd_cmd = cmd.clone();
                    pwd_cmd.words[0] = "pwd".to_string();
                    self.exit_code = self.execute_pwd(&pwd_cmd)?;
                    Ok(true)
                }
                "/bin/printf" | "/usr/bin/printf" => {
                    // Issue #2093: same literal-file gate as the pwd arm above.
                    if crate::executor::path::literal_executable_file(
                        name,
                        &self.shell_state.env_vars,
                    ) {
                        return Ok(false);
                    }
                    let mut printf_cmd = cmd.clone();
                    printf_cmd.words[0] = "printf".to_string();
                    self.exit_code = self.execute_printf(&printf_cmd)?;
                    Ok(true)
                }
                "mkdir" => self.external_mkdir(cmd),
                "touch" => self.external_touch(cmd),
                "chmod" => self.external_chmod(cmd),
                "cp" => self.external_cp(cmd),
                "rm" => self.external_rm(cmd),
                "rmdir" => self.external_rmdir(cmd),
                "cat" | "/bin/cat" | "/usr/bin/cat" => self.external_cat(cmd),
                "sed" => self.external_sed(cmd),
                "mkfifo" => self.external_mkfifo(cmd),
                "tty" | "/bin/tty" | "/usr/bin/tty" => self.external_tty(cmd),
                // #800A: the tput arm is Windows-only (unix keeps the real
                // ncurses binary, which reads the authoritative system terminfo).
                // It ADMITS only (TERM, invocation) pairs verified byte-for-byte
                // against the GNU oracle and falls through to the real PATH
                // binary for everything else, so non-admitted behavior is
                // unchanged (src/executor/tput_emulation.rs header).
                #[cfg(windows)]
                "tput" | "/bin/tput" | "/usr/bin/tput" => self.external_tput(cmd),
                _ => Ok(false),
            }
        };
        // GNU: every arm above stands in for a forked disk child
        // (execute_cmd.c:5522 execute_disk_command), so an output write
        // that meets a pipe with no readers is the child's SIGPIPE
        // death — the forked child resets SIGPIPE to SIG_DFL
        // (execute_cmd.c:1670 -> trap.c:1480 reset_signal_handlers) and
        // dies silently with status 141, the wait status the parent
        // records. It is NOT the main shell's write failure — only a
        // shell's own write stays SIG_IGN and reports `Broken pipe'
        // with status 1 (rubash#440) — so the emulation converts the
        // EPIPE-class error into the child's verdict: status 141, no
        // diagnostic, the list continues (rubash#3475 platform debt).
        let handled = match handled {
            Err(ExecuteError::BrokenPipe) => {
                self.external_write_diagnosed.set(false);
                self.exit_code = 141;
                true
            }
            Err(ExecuteError::IoError(error))
                if super::shell_options::is_broken_pipe_error(&error) =>
            {
                self.external_write_diagnosed.set(false);
                self.exit_code = 141;
                true
            }
            Err(ExecuteError::IoError(_)) if self.external_write_diagnosed.replace(false) => {
                self.exit_code = 1;
                true
            }
            other => {
                self.external_write_diagnosed.set(false);
                other?
            }
        };
        // rubash#2518: only an ANSWERED invocation may record — the
        // emulation stood in for the PATH binary the way GNU's single
        // search_for_command would have resolved it. A decline (Ok(false))
        // leaves the count entirely to the real-path record in
        // external_inner, which is GNU's one interaction for the
        // execution. `tput` records itself inside external_tput and is
        // kept out by the `emulated` gate below.
        if handled {
            self.record_emulated_command_resolution(name, emulated);
        }
        Ok(handled)
    }

    /// GNU findcmd.c:365/416 (search_for_command): a plain name resolved
    /// through PATH for execution enters the hash table with
    /// times_found=1; a repeat run bumps times_found. The emulated
    /// commands stand in for that PATH binary, so an ANSWERED emulation
    /// records the same resolution — `hash -t`/`hash -l`/`BASH_CMDS`
    /// must see it (builtins9.sub: a stale `hash -p` entry forgotten
    /// under checkhash is re-recorded by the next run). Called only
    /// after this layer handled the command: the consult itself must
    /// not count (rubash#2518).
    fn record_emulated_command_resolution(&mut self, name: &str, emulated: bool) {
        if !emulated
            || name.contains('/')
            || name.contains('\\')
            || !self.shell_state.env_vars.shell_option_enabled("hashall")
            || self
                .shell_state
                .env_vars
                .get("__RUBASH_TEMP_PATH")
                .map(String::as_str)
                == Some("1")
        {
            return;
        }
        if let Some(program) =
            crate::executor::path::find_user_command(name, &self.shell_state.env_vars)
        {
            // rubash#2696: record the as-written join when the walk
            // itself produced this program (see
            // recorded_resolution_spelling in executor::path).
            let display = crate::executor::path::recorded_resolution_spelling(
                name,
                &program,
                &self.shell_state.env_vars,
            );
            crate::builtins::hash::record_command_resolution(
                &mut self.shell_state.env_vars,
                name,
                &display,
            );
        }
    }

    /// #800A (eco-harvest SLOW list): the harvest runner paid ~300ms per
    /// `$(tput …)` spawn — kiddae/dotfiles hermine `.bashrc` sources in 9.7s
    /// across ~32 calls. Rubash's spawn floor is at parity (~0.5ms/spawn,
    /// benchmarks/29); the delta lives inside the tput child, so the arm
    /// answers admitted shapes in-process and falls through to the real
    /// binary otherwise. Admission = `resolve_admitted_tput`'s whitelist;
    /// the CHILD-VISIBLE TERM is what decides, i.e. a tempenv `TERM=x
    /// tput …` override (apply_external_environment order: last assignment
    /// wins) over the exported shell-state value — a TERM the spawned
    /// child could not see (unexported shell variable) must not be
    /// answered here either.
    #[cfg(windows)]
    fn external_tput(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        let Some(outcome) = self.admitted_tput_outcome(cmd) else {
            return Ok(false);
        };
        self.record_tput_resolution(cmd);
        match outcome {
            crate::executor::tput_emulation::TputOutcome::Bytes(bytes) => {
                self.write_cat_output(cmd, bytes.as_bytes())?;
                self.exit_code = 0;
            }
            // ncurses: an absent capability prints nothing, exits 1
            // (verified `TERM=vt100 tput setaf 1`, `TERM=linux tput smcup`).
            crate::executor::tput_emulation::TputOutcome::Absent => {
                self.exit_code = 1;
            }
        }
        Ok(true)
    }

    /// The TERM value the spawned child would actually see: a tempenv
    /// `TERM=… tput …` override (expanded exactly like
    /// apply_external_environment expands it — last assignment wins,
    /// append-assignments skip like the child-env pass skips them) over
    /// the EXPORTED shell-state value. `None` = no child-visible TERM or
    /// an empty one: GNU errors (rc 2) and the real binary keeps that
    /// face, so the arm stands down.
    #[cfg(windows)]
    fn child_visible_term(&mut self, cmd: &CommandNode) -> Option<String> {
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        let mut override_term: Option<String> = None;
        let mut saw_append = false;
        for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            if base_name != "TERM" {
                continue;
            }
            let raw = raws_aligned
                .then(|| cmd.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            let expanded_value = match expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
            {
                Some(rest) => rest.to_string(),
                None => expanded_value,
            };
            // A nameref redirecting TERM elsewhere binds the target, not
            // TERM (variables.c assign_in_env) — treat as no TERM visible.
            let Some(env_name) = self.tempenv_export_name(base_name) else {
                continue;
            };
            if env_name != "TERM" {
                continue;
            }
            if append {
                saw_append = true;
                continue;
            }
            if is_valid_process_env(&env_name, &expanded_value) {
                override_term = Some(expanded_value);
            }
        }
        if saw_append {
            // `TERM+=x` semantics differ from a plain spawn's inheritance;
            // leave the whole question to the real binary.
            return None;
        }
        if let Some(term) = override_term {
            return (!term.is_empty()).then_some(term);
        }
        // Exported shell state only: apply_child_environment crosses the
        // process boundary for EXPORTED_VARS (readonly_functions.rs), so
        // an unexported `TERM=xterm` never reaches a spawned tput.
        let term = self.shell_state.env_vars.get("TERM")?;
        crate::executor::parse_helpers::is_marked_var(
            &self.shell_state.env_vars,
            crate::executor::types::EXPORTED_VARS,
            "TERM",
        )
        .then(|| term.clone())
        .filter(|value| !value.is_empty())
    }

    /// Admission for one invocation shape, shared by the simple-command arm
    /// (`external_tput`) and the pipeline-stage inline arm: `Some(outcome)`
    /// answers in-process, `None` falls through to the real PATH binary.
    #[cfg(windows)]
    pub(in crate::executor) fn admitted_tput_outcome(
        &mut self,
        command: &CommandNode,
    ) -> Option<crate::executor::tput_emulation::TputOutcome> {
        let term = self.child_visible_term(command)?;
        crate::executor::tput_emulation::resolve_admitted_tput(&term, &command.words[1..])
    }

    /// The `&self` variant for the command-substitution external fast path
    /// (`run_external_command_substitution`): that route carries no tempenv
    /// assignments, so the child-visible TERM is the EXPORTED shell-state
    /// value alone — the same value `apply_child_environment` would hand
    /// the spawned child below.
    #[cfg(windows)]
    pub(in crate::executor) fn admitted_tput_outcome_for_words(
        &self,
        words: &[String],
    ) -> Option<crate::executor::tput_emulation::TputOutcome> {
        let term = self.shell_state.env_vars.get("TERM")?;
        let exported = crate::executor::parse_helpers::is_marked_var(
            &self.shell_state.env_vars,
            crate::executor::types::EXPORTED_VARS,
            "TERM",
        ) && !term.is_empty();
        if !exported {
            return None;
        }
        crate::executor::tput_emulation::resolve_admitted_tput(term, &words[1..])
    }

    /// Hash-table parity with the emulated family: an admitted invocation
    /// stands in for the PATH binary, so the same record_command_resolution
    /// the `emulated` list applies must run for it (builtins9.sub
    /// introspection via `hash -l`/BASH_CMDS). The fall-through records
    /// nothing — the real spawn path does it.
    #[cfg(windows)]
    pub(in crate::executor) fn record_tput_resolution(&mut self, command: &CommandNode) {
        if command.words[0].contains('/')
            || command.words[0].contains('\\')
            || !self.shell_state.env_vars.shell_option_enabled("hashall")
            || self
                .shell_state
                .env_vars
                .get("__RUBASH_TEMP_PATH")
                .map(String::as_str)
                == Some("1")
        {
            return;
        }
        if let Some(program) =
            crate::executor::path::find_user_command("tput", &self.shell_state.env_vars)
        {
            // rubash#2696: same recorded-spelling rule as the plain
            // record sites (see recorded_resolution_spelling).
            let display = crate::executor::path::recorded_resolution_spelling(
                "tput",
                &program,
                &self.shell_state.env_vars,
            );
            crate::builtins::hash::record_command_resolution(
                &mut self.shell_state.env_vars,
                "tput",
                &display,
            );
        }
    }

    fn external_tty(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): the emulation
        // evaluates exactly two shapes -- `-s` (either stdin state)
        // and a bare invocation whose stdin is not a terminal
        // (`not a tty`, status 1; the non-tty case is the
        // compatibility-critical path for bashdb command input).
        // Everything else declines to the real binary: an extra
        // operand is GNU's usage error (exit 2) and was silently
        // ignored here, other options (--help/--version included)
        // are unimplemented, and a bare invocation on a terminal
        // would have to print a device name the emulation cannot
        // know -- the `/dev/tty` it used to print is fabricated (no
        // such name on Windows, the wrong name everywhere else).
        let mut silent = false;
        for arg in &cmd.words[1..] {
            match arg.as_str() {
                "-s" | "--silent" | "--quiet" => silent = true,
                _ => return Ok(false),
            }
        }
        let on_terminal = std::io::stdin().is_terminal();
        if !silent && on_terminal {
            return Ok(false);
        }
        if !silent {
            self.write_cat_output(cmd, b"not a tty\n")?;
        }
        self.exit_code = if on_terminal { 0 } else { 1 };
        Ok(true)
    }

    /// rubash#3333 — GNU coreutils mkdir.c `make_ancestors`:
    /// `mkdir -p` creates the operand component by component, and
    /// on failure the diagnostic names the operand text truncated
    /// after the first failing component (`a/b` with `a` a file
    /// reports 'a'; `a/./b` and `a//b` keep their literal
    /// separators). Each prefix resolves through the same
    /// operand-root convergence as the whole operand (the #3276
    /// cwd-anchor route for a deleted session cwd), and a
    /// single-level `create_dir` per prefix keeps the At arm's
    /// mkdirat semantics. Any create failure gets a follow-up
    /// stat, not just EEXIST: on the simulated (Windows) face a
    /// bare create of an already-existing component — a drive
    /// root such as `/c` above all — can answer EACCES instead,
    /// while GNU's `-p` contract treats every pre-existing
    /// component as success (the `golden_nvm_load` shape). The
    /// stat decides: a directory continues the walk, a
    /// non-directory is ENOTDIR, and a stat failure returns the
    /// original create error (a dangling symlink keeps GNU's
    /// EEXIST; a genuine failure keeps its own errno). An empty
    /// operand has no component to fail on: GNU reports ''
    /// ENOENT.
    fn mkdir_create_parents(&self, operand: &str) -> Result<(), (io::Error, String)> {
        if operand.is_empty() {
            // Portable construction: shared code names no `libc::`
            // constant (E0433 on Windows, where this file has no
            // unconditional libc import). Kind + GNU strerror text
            // via io::Error::new — the shape used across the crate
            // (command_input_scope.rs, shell_options.rs) — and the
            // diagnostic rendered by posix_errors::message stays
            // byte-identical to the raw-errno form.
            return Err((
                io::Error::new(io::ErrorKind::NotFound, "No such file or directory"),
                String::new(),
            ));
        }
        // An operand of only slashes ("/", "//") names the root
        // itself: one prefix, the whole operand.
        let mut prefixes = mkdir_parent_prefixes(operand);
        if prefixes.is_empty() {
            prefixes.push(operand);
        }
        // rubash#4150 (Windows face): two prefix shapes must not
        // take the plain per-prefix funnel resolution. A bare
        // drive prefix of a drive-absolute operand (`C:` in
        // `C:/x`) is the drive ROOT — GNU make_ancestors never
        // creates the root — while the funnel encodes it as the
        // relative name `C<U+F03A>`, which the session path
        // cwd-joins into a stray directory in the cwd. And when
        // a non-final component carries a colon (`x:y/z`),
        // independent resolution is not chain-preserving: the
        // funnel encodes a colon only in the FINAL component, so
        // the prefix `x:y` lands under its encoded name while the
        // full operand keeps the literal colon, and the operand's
        // parent is never the directory the walk just created.
        // Such operands resolve as a chain instead: the first
        // prefix as usual (or as the drive root), each later
        // prefix by resolving only the component it adds — as a
        // standalone final component — and joining it onto the
        // previous prefix's resolved path. Every other operand
        // resolves exactly as before. The bare `C:` OPERAND (no
        // following '/') keeps the funnel's relative colon-name
        // encoding: the Git Bash agreement of the report's
        // example 3 rides on it, so the funnel itself is
        // deliberately untouched.
        let chain_walk = cfg!(windows) && mkdir_colon_component_chains(operand);
        let mut chain_parent: Option<std::path::PathBuf> = None;
        let mut previous_prefix_len = 0usize;
        for prefix in prefixes {
            let mut native = shell_path_to_windows(prefix, &self.shell_state.env_vars);
            if cfg!(windows) {
                if let Some(drive) = mkdir_drive_root_prefix(operand, prefix) {
                    native = std::path::PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
                } else if chain_walk {
                    if let Some(parent) = &chain_parent {
                        let component = prefix[previous_prefix_len..].trim_start_matches('/');
                        if !component.is_empty() && !component.contains('/') {
                            native = parent
                                .join(shell_path_to_windows(component, &self.shell_state.env_vars));
                        }
                    }
                }
                if chain_walk {
                    chain_parent = Some(native.clone());
                }
            }
            previous_prefix_len = prefix.len();
            let joined = self.session_path(native.clone());
            let node = CpNode::at_root(self.cp_operand_root(&native, &joined));
            match node.create_dir() {
                Ok(()) => {}
                // rubash#3333 rework (captain review §7.1): the
                // follow-up stat runs on every create failure, not
                // only EEXIST — see the fn doc comment. On unix an
                // existing component always answers EEXIST, so the
                // widened trigger is observably identical there.
                Err(error) => match node.stat() {
                    Ok(stat) if stat.is_dir => {}
                    Ok(_) => {
                        return Err((
                            io::Error::new(io::ErrorKind::NotADirectory, "Not a directory"),
                            prefix.to_string(),
                        ));
                    }
                    Err(_) => return Err((error, prefix.to_string())),
                },
            }
        }
        Ok(())
    }

    fn external_mkdir(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): the parse below
        // implements -p/--parents exactly; every other option shape
        // was accepted and dropped (-m's mode is consumed and never
        // applied, -v never prints, unknown options are silently
        // swallowed while the directory is still created). Those
        // shapes decline to the real binary (mkdir_declines).
        if mkdir_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        // GNU mkdir (coreutils) parses options before operands: -p creates
        // parents (and only -p does — without it mkdir(2) is single-level
        // and a missing parent is ENOENT), -m MODE consumes a value,
        // -v is verbose; `--` ends option parsing so a following `-p` is
        // an operand. Without this the flag itself became a literal
        // directory entry (`mkdir -p d` created `./-p`).
        let mut mode_value_pending = false;
        let mut no_more_flags = false;
        let mut parents = false;
        let mut failed = false;
        let mut operands = 0usize;
        // coreutils diagnostics are the emulated command's own stderr:
        // they go through the command's redirections like any external
        // command's output (rubash#1372: `mkdir ... >f 2>&1` must create
        // f holding the message), never straight to the terminal, and
        // they carry no shell diagnostic prefix.
        let mut stderr: Vec<u8> = Vec::new();
        for word in &cmd.words[1..] {
            // cmd.words are the already-expanded argv: the simple-command
            // executor ran each word through expand_command_words once
            // (execute_cmd.c execute_disk_command -> expand_words), which
            // performs quote removal — a single-quoted/escaped operand like
            // '$FIX/d' or \$FIX/d arrives with its quotes gone and a
            // LIVE-looking `$`. Re-running expand_word here is a second
            // expansion pass that re-scans that literal text and silently
            // creates a different path (issue #555, sibling of #511/#177).
            // Use the argv as-is; glob expansion already happened once at
            // dispatch. Same rule as external_sed (rubash#177) and
            // external_cat (rubash#511).
            let expanded = word.as_str();
            if !no_more_flags && !mode_value_pending && expanded == "--" {
                no_more_flags = true;
                continue;
            }
            if !no_more_flags && !mode_value_pending && expanded.starts_with('-') && expanded != "-"
            {
                if expanded == "-m" {
                    mode_value_pending = true;
                } else if expanded == "-p" || expanded == "--parents" {
                    parents = true;
                } else if !expanded.starts_with("--")
                    && expanded[1..].chars().all(|ch| "pvm".contains(ch))
                {
                    // Bundled short flags (-pv, -vp); a bundle carrying m
                    // (-pm) takes its mode from the next word.
                    if expanded.contains('p') {
                        parents = true;
                    }
                    if expanded.contains('m') {
                        mode_value_pending = true;
                    }
                }
                continue;
            }
            if mode_value_pending {
                mode_value_pending = false;
                continue;
            }
            // coreutils mkdir.c: a failed operand reports
            // `mkdir: cannot create directory 'NAME': <strerror>' and the
            // loop continues with the remaining operands, leaving status 1.
            // The wrapper is the cosmetic part rubash#280 fixes:
            // propagating the io::Error with `?` printed a bare
            // `<script>: line N: Invalid argument` with no mkdir context
            // (an NTFS-invalid wildcard name such as `x*s' triggers it on
            // Windows while ext4 accepts it). rubash#1372: the previous
            // code also called create_dir_all unconditionally, which
            // masked the single-level mkdir(2) semantics — a missing
            // parent must fail ENOENT without -p, not silently create
            // the whole chain (on the Android/Termux host it surfaced as
            // a bogus EROFS instead).
            operands += 1;
            // rubash#3276: the operand root resolves ONCE here,
            // through the same convergence as emulated cp
            // (cp_operand_root) — a relative operand under a
            // deleted session cwd walks from the cwd anchor's
            // inode via mkdirat, so an escape to the parent
            // creates there while a create aimed into the dead
            // directory itself keeps the kernel's ENOENT; every
            // other shape keeps the plain joined path.
            let native = shell_path_to_windows(expanded, &self.shell_state.env_vars);
            let joined = self.session_path(native.clone());
            let node = CpNode::at_root(self.cp_operand_root(&native, &joined));
            // rubash#3333: -p walks the operand component by
            // component (GNU coreutils mkdir.c make_ancestors) and
            // the diagnostic names the operand text truncated
            // after the first failing component — `a/b` with `a`
            // a file reports 'a', not the whole operand. The
            // single-level arm keeps reporting the operand itself.
            let result: Result<(), (io::Error, String)> = if parents {
                self.mkdir_create_parents(expanded)
            } else if expanded.is_empty() {
                // GNU mkdir("") fails ENOENT; the raw create_dir
                // below would answer EEXIST against the session
                // cwd itself.
                Err((
                    io::Error::new(io::ErrorKind::NotFound, "No such file or directory"),
                    expanded.to_string(),
                ))
            } else {
                node.create_dir()
                    .map_err(|error| (error, expanded.to_string()))
            };
            if let Err((error, name)) = result {
                writeln!(
                    stderr,
                    "mkdir: cannot create directory '{}': {}",
                    name,
                    crate::posix_errors::message(&error)
                )?;
                failed = true;
            }
        }
        if operands == 0 {
            // GNU coreutils 9.4 mkdir.c: an invocation whose words are
            // all options (or a bare `--`) has no operand — it reports
            // `mkdir: missing operand` and exits 1. The loop above
            // silently succeeded with rc 0 on that shape (rubash#2043
            // A1: a fake success on an error input).
            writeln!(stderr, "mkdir: missing operand")?;
            writeln!(stderr, "Try 'mkdir --help' for more information.")?;
            failed = true;
        }
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        self.exit_code = i32::from(failed);
        Ok(true)
    }

    fn external_touch(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): -h is parsed as
        // a no-op below, so the stamp lands on the symlink's TARGET
        // where GNU touches the link itself; and an invocation with
        // no operands exits 0 silently where GNU reports a missing
        // file operand. Both shapes decline (touch_declines); the
        // delegation further down already covers --help/--version
        // and out-of-grammar dates.
        if touch_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        // GNU coreutils touch.c do_touch: for an EXISTING operand,
        // utimensat(AT_FDCWD, file, NULL, 0) stamps atime and mtime with
        // the current time — the file is opened O_WRONLY only when it has
        // to be created, and the content is never truncated or rewritten.
        // A missing operand is created empty (unless -c/--no-create) and
        // then stamped. Every operand is processed independently: a
        // failure prints `touch: cannot touch 'FILE': ...` and the loop
        // continues, leaving exit status 1 (touch.c do_touch loop).
        //
        // rubash#1069: the timestamp options carry their REAL time, not
        // "now": -r copies the reference file's atime/mtime, -t parses
        // [[CC]YY]MMDDhhmm[.ss] as local time, and -d accepts @epoch,
        // "now", and ISO-8601 local date-times. A -d string outside that
        // grammar (GNU's getdate accepts far more) and --version/--help
        // delegate to the real PATH binary when one resolves — the
        // emulation must not silently stamp the current time where GNU
        // would stamp the requested time or print its own version. With
        // no real binary to delegate to, an unparseable date is GNU's
        // `invalid date format` error and nothing is touched.
        let mut failed = false;
        let mut create_missing = true;
        let mut stamp_accessed = true;
        let mut stamp_modified = true;
        // The stamp is resolved after the option loop from the LAST
        // -t/-d/-r, in GNU's evaluation order (rubash#1948): -t
        // converts eagerly (a bad stamp errors on sight, even when a
        // later option would supersede it), while -d and -r are only
        // recorded — a superseded -r is never stat'ed and a
        // superseded -d never parsed, so `touch -r missing -r good
        // out` succeeds. Of the survivors, the reference file is
        // evaluated before the date grammar (rubash#1846) and the
        // date wins the value; -t combined with either is the
        // separate "more than one source" error.
        let mut stamp_t: Option<(SystemTime, SystemTime)> = None;
        let mut date_text: Option<String> = None;
        let mut ref_file: Option<String> = None;
        let mut info_request = false;
        let mut operands: Vec<String> = Vec::new();
        // coreutils diagnostics are the emulated command's own stderr
        // (rubash#1846): buffered and routed through the command's
        // redirections via write_buffered_builtin_output, never
        // straight to the terminal with eprintln!. A getopt failure
        // is terminal in GNU (message + Try line, nothing touched),
        // so the option-error arms flush and return at once.
        let mut stderr: Vec<u8> = Vec::new();
        let mut no_more_options = false;
        let mut index = 1;
        while let Some(word) = cmd.words.get(index) {
            index += 1;
            // argv as-is — no second expand_word pass (issue #555, see
            // external_mkdir): option/operand classification runs on the
            // same final text getopt would see in the real touch.exe.
            let expanded = word.as_str();
            if no_more_options || !expanded.starts_with('-') || expanded == "-" {
                operands.push(expanded.to_owned());
                continue;
            }
            if expanded == "--" {
                no_more_options = true;
                continue;
            }
            if let Some(long) = expanded.strip_prefix("--") {
                let (typed, attached) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let entry = match resolve_long_option(typed, TOUCH_LONG_OPTIONS) {
                    LongResolution::Matched(entry) => entry,
                    // No touch table entry is no_abbrev.
                    LongResolution::Abbreviated(entry) => entry,
                    LongResolution::Unknown => {
                        diag_unrecognized_option(&mut stderr, "touch", expanded);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Ambiguous(candidates) => {
                        diag_ambiguous_option(&mut stderr, "touch", expanded, &candidates);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                };
                // rubash#1946: a no-argument option given `=value`.
                if entry.arg == LongArg::NoArg && attached.is_some() {
                    diag_option_no_argument_allowed(&mut stderr, "touch", entry.name);
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
                match entry.name {
                    "date" | "reference" | "time" => {
                        let value = match attached {
                            Some(value) => Some(value.to_string()),
                            None => {
                                let value = cmd.words.get(index).cloned();
                                index += 1;
                                value
                            }
                        };
                        // rubash#1947: a missing value is a getopt
                        // error with its own diagnostic, never a
                        // silent failure bit with empty stderr.
                        let Some(value) = value else {
                            diag_option_requires_argument(&mut stderr, "touch", entry.name);
                            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        };
                        match entry.name {
                            "date" => date_text = Some(value),
                            "reference" => ref_file = Some(value),
                            _ => match argmatch(&value, TOUCH_TIME_VALUES) {
                                ArgMatch::Matched(_, 0) => stamp_modified = false,
                                ArgMatch::Matched(_, _) => stamp_accessed = false,
                                ArgMatch::Invalid => {
                                    diag_invalid_value(
                                        &mut stderr,
                                        "touch",
                                        "time",
                                        &value,
                                        false,
                                        TOUCH_TIME_VALID_LINES,
                                    );
                                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                                ArgMatch::Ambiguous => {
                                    diag_invalid_value(
                                        &mut stderr,
                                        "touch",
                                        "time",
                                        &value,
                                        true,
                                        TOUCH_TIME_VALID_LINES,
                                    );
                                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                            },
                        }
                    }
                    "no-create" => create_missing = false,
                    // Decline-disposition (touch_declines routed the
                    // invocation); defensive fallback.
                    "no-dereference" => return Ok(false),
                    "version" | "help" => info_request = true,
                    _ => unreachable!("the resolver only returns table names"),
                }
                continue;
            }
            let shorts = &expanded[1..];
            let mut position = 0;
            while position < shorts.len() {
                let flag = shorts[position..].chars().next().unwrap_or('\0');
                position += flag.len_utf8();
                match flag {
                    'c' => create_missing = false,
                    // rubash#1944: -f is GNU's legacy no-op flag,
                    // silently accepted since the 1990s.
                    'f' => {}
                    'a' => stamp_modified = false,
                    'm' => stamp_accessed = false,
                    'h' => {}
                    // -t/-d/-r take a value: the rest of this cluster when
                    // attached (-t202001010000), else the next word.
                    't' | 'd' | 'r' => {
                        let rest = &shorts[position..];
                        let value = if !rest.is_empty() {
                            Some(rest.to_string())
                        } else {
                            let value = cmd.words.get(index).cloned();
                            index += 1;
                            value
                        };
                        // rubash#1947: a missing value is a getopt
                        // error with its own diagnostic.
                        let Some(value) = value else {
                            diag_short_option_requires_argument(&mut stderr, "touch", flag);
                            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        };
                        match flag {
                            // -t converts eagerly (coreutils
                            // posixtime): a bad stamp errors on
                            // sight, even when a later -t would
                            // supersede it (rubash#1948).
                            't' => match parse_touch_stamp_time(&value) {
                                Some(time) => stamp_t = Some((time, time)),
                                None => {
                                    let _ =
                                        writeln!(stderr, "touch: invalid date format '{}'", value);
                                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                            },
                            'd' => date_text = Some(value),
                            _ => ref_file = Some(value),
                        }
                        break;
                    }
                    bad => {
                        diag_invalid_short_option(&mut stderr, "touch", bad);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                }
            }
        }
        // -t is the POSIX time source: combined with a surviving -d
        // or -r it is its own error (measured against coreutils 9.4;
        // the verdict precedes the -r stat and the -d evaluation).
        if stamp_t.is_some() && (date_text.is_some() || ref_file.is_some()) {
            let _ = writeln!(
                stderr,
                "touch: cannot specify times from more than one source"
            );
            diag_try_line(&mut stderr, "touch");
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }
        // Deferred evaluation of the surviving -r/-d (rubash#1948),
        // in GNU's order: the reference file first, then the date
        // grammar; the date wins the value.
        let mut ref_stamp: Option<(SystemTime, SystemTime)> = None;
        let mut ref_error: Option<String> = None;
        if let Some(reference) = &ref_file {
            // rubash#3276: the -r reference is a path operand of
            // this command in everything but name — it resolves
            // through the same root convergence as the operands
            // below (cp_operand_root), so a reference in the dead
            // directory's parent stats from the anchor inode.
            let ref_native = shell_path_to_windows(reference, &self.shell_state.env_vars);
            let ref_joined = self.session_path(ref_native.clone());
            let ref_node = CpNode::at_root(self.cp_operand_root(&ref_native, &ref_joined));
            match ref_node.stat() {
                Ok(stat) => {
                    ref_stamp = Some((stat.accessed, stat.modified));
                }
                Err(error) => {
                    ref_error = Some(format!(
                        "touch: failed to get attributes of '{}': {}",
                        reference,
                        crate::posix_errors::message(&error)
                    ));
                }
            }
        }
        let mut date_stamp: Option<(SystemTime, SystemTime)> = None;
        // The surviving -d, when it falls outside the evaluated
        // grammar (delegation decides its fate below).
        let mut unevaluated_date: Option<String> = None;
        if let Some(text) = &date_text {
            match parse_touch_date_string(text) {
                Some(time) => date_stamp = Some((time, time)),
                None => unevaluated_date = Some(text.clone()),
            }
        }
        // Delegation: --version/--help and dates outside the evaluated
        // grammar belong to the real binary whenever one resolves.
        let real_touch =
            crate::executor::path::find_user_command("touch", &self.shell_state.env_vars);
        if (info_request || unevaluated_date.is_some()) && !failed && real_touch.is_some() {
            return Ok(false);
        }
        // GNU evaluates the reference file before the date grammar:
        // a failed -r is the only diagnostic when both are wrong.
        if let Some(line) = &ref_error {
            writeln!(stderr, "{line}")?;
            failed = true;
        } else if let Some(value) = &unevaluated_date {
            writeln!(stderr, "touch: invalid date format '{}'", value)?;
            failed = true;
        }
        if failed {
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }
        let stamp = date_stamp.or(ref_stamp).or(stamp_t);
        let (stamp_atime, stamp_mtime) = stamp.unwrap_or_else(|| {
            let now = SystemTime::now();
            (now, now)
        });
        for expanded in operands {
            // rubash#3276: the operand root resolves ONCE here,
            // through the same convergence as emulated cp
            // (cp_operand_root) — the stamp and the create below
            // walk from the cwd anchor's inode under a deleted
            // session cwd, so `../f` stamps the real parent file
            // while a create aimed into the dead directory itself
            // keeps the kernel's ENOENT.
            let native = shell_path_to_windows(&expanded, &self.shell_state.env_vars);
            let joined = self.session_path(native.clone());
            let node = CpNode::at_root(self.cp_operand_root(&native, &joined));
            let make_times = || {
                let mut times = std::fs::FileTimes::new();
                if stamp_accessed {
                    times = times.set_accessed(stamp_atime);
                }
                if stamp_modified {
                    times = times.set_modified(stamp_mtime);
                }
                times
            };
            // GNU touch stamps an EXISTING operand through
            // utimensat (touch.c do_touch) — it never opens the
            // operand, so directories (EISDIR on a write open,
            // rubash#2105: nvm's `touch -t ... "$lock"` aging a lock
            // directory), fifos (any open blocks), and read-only
            // files all take the stamp. stamp_existing_operand is
            // that shape; a missing operand keeps the create flow
            // below, classified by its NotFound error.
            let stamped = node.stamp_existing(
                stamp_accessed.then_some(stamp_atime),
                stamp_modified.then_some(stamp_mtime),
                &make_times,
            );
            let outcome = match stamped {
                Ok(()) => Ok(()),
                // -c on a missing operand: GNU touch skips it silently
                // (touch.c: no_create + ENOENT -> no error, no create).
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create_missing => {
                    Ok(())
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => node
                    .create_empty()
                    .and_then(|file| file.set_times(make_times())),
                Err(error) => Err(error),
            };
            if let Err(error) = outcome {
                writeln!(
                    stderr,
                    "touch: cannot touch '{}': {}",
                    expanded,
                    crate::posix_errors::message(&error)
                )?;
                failed = true;
            }
        }
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        self.exit_code = if failed { 1 } else { 0 };
        Ok(true)
    }
}

/// Stamp an existing `touch` operand (rubash#2105). Existence is
/// classified by stat (following symlinks, as GNU's utimensat with
/// flags 0 does): a missing operand returns the NotFound error the
/// caller's create / -c flow keys on. On unix the stamp is the
/// utimensat syscall itself — no open, so directories, fifos, and
/// read-only files stamp exactly as under GNU. On other platforms
/// the stamp goes through a handle: write-open first, then the
/// read-open shape `cp_apply_preserved` falls back to (a directory
/// takes SetFileTime on a read/backup-semantics handle, the same
/// outcome WinuxCmd's touch reaches via FILE_WRITE_ATTRIBUTES).
fn stamp_existing_operand(
    target: &std::path::Path,
    atime: Option<SystemTime>,
    mtime: Option<SystemTime>,
    make_times: &dyn Fn() -> std::fs::FileTimes,
) -> std::io::Result<()> {
    // Each platform arm consumes only one stamp representation.
    #[cfg(unix)]
    let _ = make_times;
    #[cfg(not(unix))]
    let _ = (atime, mtime);
    std::fs::metadata(target)?;
    #[cfg(unix)]
    {
        touch_utimensat(target, atime, mtime)
    }
    #[cfg(not(unix))]
    {
        File::options()
            .write(true)
            .open(target)
            .and_then(|file| file.set_times(make_times()))
            .or_else(|_| File::open(target).and_then(|file| file.set_times(make_times())))
    }
}

/// utimensat(AT_FDCWD, path, times, 0) with UTIME_OMIT for the
/// side `-a`/`-m` did not select. SystemTime values before the
/// epoch convert to the matching negative timespec.
#[cfg(unix)]
fn touch_utimensat(
    target: &std::path::Path,
    atime: Option<SystemTime>,
    mtime: Option<SystemTime>,
) -> std::io::Result<()> {
    touch_utimensat_at(libc::AT_FDCWD, target, atime, mtime)
}

/// The (dirfd, relative path) form of touch_utimensat: the same
/// stamp resolved against an explicit directory handle instead of
/// the process cwd (rubash#3276 — a CpNode's anchor root spends
/// it, so a touch operand under a deleted session cwd is stamped
/// by the same kernel walk GNU's forked touch child performs).
#[cfg(unix)]
fn touch_utimensat_at(
    dir_fd: std::os::unix::io::RawFd,
    target: &std::path::Path,
    atime: Option<SystemTime>,
    mtime: Option<SystemTime>,
) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    // `libc::time_t` is deprecated on musl/ohos targets and the niubash
    // cross-target checks compile this crate with `-D warnings`
    // (rubash#2146). The casts below target the `tv_sec` field's own
    // type, so allowing the alias locally changes no conversion on any
    // target; see the twins in printf/zone.rs and
    // `local_utc_offset_seconds` below.
    #[allow(deprecated)]
    fn to_timespec(value: Option<SystemTime>) -> libc::timespec {
        let Some(value) = value else {
            return libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT as libc::c_long,
            };
        };
        match value.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(elapsed) => libc::timespec {
                tv_sec: elapsed.as_secs() as libc::time_t,
                tv_nsec: elapsed.subsec_nanos() as libc::c_long,
            },
            Err(before) => {
                let elapsed = before.duration();
                if elapsed.subsec_nanos() == 0 {
                    libc::timespec {
                        tv_sec: -(elapsed.as_secs() as libc::time_t),
                        tv_nsec: 0,
                    }
                } else {
                    libc::timespec {
                        tv_sec: -(elapsed.as_secs() as libc::time_t) - 1,
                        tv_nsec: 1_000_000_000 - elapsed.subsec_nanos() as libc::c_long,
                    }
                }
            }
        }
    }
    let times = [to_timespec(atime), to_timespec(mtime)];
    let c_path = std::ffi::CString::new(target.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let rc = unsafe { libc::utimensat(dir_fd, c_path.as_ptr(), times.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// GNU touch -t [[CC]YY]MMDDhhmm[.ss], interpreted as LOCAL time
/// (coreutils touch.c posarg + posixtime). Years 69-99 are 19xx, 00-68
/// are 20xx; the 8-digit form uses the current year.
fn parse_touch_stamp_time(value: &str) -> Option<SystemTime> {
    let (main, second) = match value.split_once('.') {
        Some((main, frac)) => {
            if frac.len() != 2 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (main, frac.parse::<u32>().ok()?)
        }
        None => (value, 0),
    };
    if !main.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, rest) = match main.len() {
        8 => (current_local_year(), main),
        10 => {
            let yy = main[..2].parse::<i64>().ok()?;
            (if yy >= 69 { 1900 + yy } else { 2000 + yy }, &main[2..])
        }
        12 => (main[..4].parse::<i64>().ok()?, &main[4..]),
        _ => return None,
    };
    let month = rest[0..2].parse::<u32>().ok()?;
    let day = rest[2..4].parse::<u32>().ok()?;
    let hour = rest[4..6].parse::<u32>().ok()?;
    let minute = rest[6..8].parse::<u32>().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    local_civil_to_system_time(year, month, day, hour, minute, second)
}

/// The -d forms the emulation evaluates exactly (rubash#1069): `@epoch`,
/// `now`, and ISO-8601 local date-times `YYYY-MM-DD[ T]HH:MM[:SS]`
/// (a bare date means local midnight). Anything else delegates to the
/// real binary or errors, like GNU's getdate grammar would decide.
fn parse_touch_date_string(value: &str) -> Option<SystemTime> {
    let text = value.trim();
    if let Some(epoch) = text.strip_prefix('@') {
        let seconds: i64 = epoch.parse().ok()?;
        return Some(system_time_from_epoch_seconds(seconds));
    }
    if text.eq_ignore_ascii_case("now") {
        return Some(SystemTime::now());
    }
    let (date, time) = match text.split_once(['T', ' ']) {
        Some((date, time)) => (date, Some(time.trim())),
        None => (text, None),
    };
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hour, minute, second) = match time {
        None => (0, 0, 0),
        Some(time) => {
            let mut parts = time.split(':');
            let hour: u32 = parts.next()?.parse().ok()?;
            let minute: u32 = parts.next()?.parse().ok()?;
            let second: u32 = match parts.next() {
                Some(part) => part.parse().ok()?,
                None => 0,
            };
            if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
                return None;
            }
            (hour, minute, second)
        }
    };
    local_civil_to_system_time(year, month, day, hour, minute, second)
}

/// Local civil time -> SystemTime via the C library's UTC offset
/// (two passes so a DST boundary picks the offset in force at the
/// target instant). Non-unix hosts have no localtime_r here and treat
/// the civil time as UTC — the pre-#1069 approximation narrowed to
/// this one conversion.
fn local_civil_to_system_time(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<SystemTime> {
    let days = days_from_civil(year, month, day);
    let naive = days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    let epoch = naive - local_utc_offset_seconds(naive);
    let epoch = naive - local_utc_offset_seconds(epoch);
    Some(system_time_from_epoch_seconds(epoch))
}

fn system_time_from_epoch_seconds(epoch: i64) -> SystemTime {
    if epoch >= 0 {
        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(epoch as u64)
    } else {
        SystemTime::UNIX_EPOCH - std::time::Duration::from_secs(epoch.unsigned_abs())
    }
}

/// Howard Hinnant's days-from-civil: days since 1970-01-01 for a
/// proleptic Gregorian date (the inverse of identity.rs civil_from_days).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = if month > 2 {
        i64::from(month) - 3
    } else {
        i64::from(month) + 9
    };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn current_local_year() -> i64 {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let local = now + local_utc_offset_seconds(now);
    let days = local.div_euclid(86_400);
    // civil_from_days (Hinnant), year component only.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    if mp >= 10 {
        year + 1
    } else {
        year
    }
}

#[cfg(unix)]
// `libc::time_t` is deprecated on musl/ohos targets and the niubash
// cross-target checks compile this crate with `-D warnings`; see the twin in
// printf/zone.rs. The value domain is an epoch second count that
// `localtime_r` consumes unchanged, so allow the alias locally.
#[allow(deprecated)]
fn local_utc_offset_seconds(epoch: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let time = epoch as libc::time_t;
    if unsafe { libc::localtime_r(&time, &mut tm) }.is_null() {
        0
    } else {
        // clippy::useless_conversion: tm_gmtoff is c_long (i64) on the
        // 64-bit linux targets; the widening is real on armv7 bionic.
        #[allow(clippy::useless_conversion)]
        let offset = i64::from(tm.tm_gmtoff);
        offset
    }
}

#[cfg(not(unix))]
fn local_utc_offset_seconds(_epoch: i64) -> i64 {
    0
}
impl Executor {
    fn external_cp(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): option shapes
        // the parse below accepts but does not implement decline
        // before any work happens (cp_declines): link creation,
        // no-dereference policy, --parents, the backup machinery,
        // context, force, --update values other than the implemented
        // `older` semantics, and the --help/--version info requests.
        if cp_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        // GNU cp (coreutils cp.c) parses long and short options before and
        // between operands, and `--` ends option parsing. -r/-R/-a recurse
        // into directories, -n/--no-clobber skips files that already exist
        // (and warns that the short form is non-portable), -i/--interactive
        // prompts before overwriting, -v/--verbose prints `'src' -> 'dst',
        // -u/--update copies only when the source is newer or the destination
        // is absent, --remove-destination unlinks the destination first, and
        // -t/--target-directory routes every operand into one directory.
        // -p/--preserve keeps the source's attributes on the
        // destination (niubash#533: the flags used to parse as no-ops, so
        // the destination always took the copy time); -a/--archive is
        // -dR --preserve=all, so it preserves too. The preserve list is
        // validated through argmatch and every attribute is actionable
        // (rubash#1941): mode/timestamps are stamped, links keeps hard
        // links linked, xattr/context copy through the unix attribute
        // store; ownership alone parses and is skipped, matching what
        // an unprivileged GNU cp can actually honor.
        // Formerly "tolerated but unimplemented" shapes (-f, -l, -s,
        // -d/-P, --parents, --backup, -S/--suffix) are no longer
        // tolerated: cp_declines turns them away above, since the
        // emulation does not implement them; the no-op arms in the
        // parse below remain only as a defensive fallback.
        let mut recursive = false;
        let mut preserve = CpPreserve::default();
        let mut no_clobber = false;
        let mut interactive = false;
        let mut verbose = false;
        let mut update_only = false;
        let mut remove_dest = false;
        let mut target_dir: Option<String> = None;
        let mut no_more_flags = false;
        let mut operands: Vec<String> = Vec::new();

        // coreutils diagnostics are the emulated command's own stderr:
        // bare `cp: ...` lines with no shell diagnostic prefix
        // (rubash#1596; same convention as mkdir, rubash#1372). The
        // sites below previously formatted through a `prefix` variable
        // holding self.diagnostic_prefix().
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let mut words = cmd.words[1..].iter();

        while let Some(word) = words.next() {
            // argv as-is — no second expand_word pass (issue #555, see
            // external_mkdir): option/operand classification runs on the
            // same final text getopt would see in the real cp.exe.
            let expanded = word.as_str();
            if no_more_flags {
                operands.push(expanded.to_owned());
                continue;
            }
            if expanded == "--" {
                no_more_flags = true;
                continue;
            }
            if expanded == "-" || !expanded.starts_with('-') {
                operands.push(expanded.to_owned());
                continue;
            }
            if let Some(rest) = expanded.strip_prefix("--") {
                let (typed, attached) = match rest.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (rest, None),
                };
                let entry = match resolve_long_option(typed, CP_LONG_OPTIONS) {
                    LongResolution::Matched(entry) => entry,
                    // No cp table entry is no_abbrev.
                    LongResolution::Abbreviated(entry) => entry,
                    LongResolution::Unknown => {
                        diag_unrecognized_option(&mut stderr, "cp", expanded);
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Ambiguous(candidates) => {
                        diag_ambiguous_option(&mut stderr, "cp", expanded, &candidates);
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                };
                // rubash#1946: a no-argument option given `=value`
                // is a getopt error, reported under the canonical
                // name even when an abbreviation was typed.
                if entry.arg == LongArg::NoArg && attached.is_some() {
                    diag_option_no_argument_allowed(&mut stderr, "cp", entry.name);
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
                match entry.name {
                    "recursive" => recursive = true,
                    "archive" => {
                        // -a is -dR --preserve=all (the -d leg
                        // declines; the preserve leg is all five).
                        recursive = true;
                        preserve.set_all(true);
                    }
                    "no-clobber" => no_clobber = true,
                    "interactive" => interactive = true,
                    "verbose" => verbose = true,
                    // The emulation always follows links, so these
                    // two are honest no-ops.
                    "dereference" | "logical" => {}
                    "preserve" | "no-preserve" => {
                        // --preserve's list is optional and never
                        // consumes the next word; --no-preserve's
                        // list is required (attached or next word).
                        let list = if entry.arg == LongArg::Required {
                            match attached.or_else(|| words.next().map(|next| next.as_str())) {
                                Some(value) => Some(value),
                                None => {
                                    diag_option_requires_argument(&mut stderr, "cp", entry.name);
                                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                            }
                        } else {
                            attached
                        };
                        // rubash#1941: the list is validated through
                        // argmatch — an unknown or ambiguous element
                        // is the measured diagnostic, never a silent
                        // drop.
                        if let Err(bad) =
                            cp_apply_preserve_list(list, &mut preserve, entry.name == "preserve")
                        {
                            diag_invalid_value(
                                &mut stderr,
                                "cp",
                                entry.name,
                                &bad.text,
                                bad.ambiguous,
                                CP_PRESERVE_VALID_LINES,
                            );
                            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        }
                    }
                    "update" => match attached {
                        None => update_only = true,
                        Some(text) => match argmatch(text, CP_UPDATE_VALUES) {
                            ArgMatch::Matched("older", _) => update_only = true,
                            // all/none are decline-disposition
                            // (cp_declines routed them); defensive.
                            ArgMatch::Matched(_, _) => return Ok(false),
                            ArgMatch::Invalid => {
                                diag_invalid_value(
                                    &mut stderr,
                                    "cp",
                                    "update",
                                    text,
                                    false,
                                    CP_UPDATE_VALID_LINES,
                                );
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                self.exit_code = 1;
                                return Ok(true);
                            }
                            ArgMatch::Ambiguous => {
                                diag_invalid_value(
                                    &mut stderr,
                                    "cp",
                                    "update",
                                    text,
                                    true,
                                    CP_UPDATE_VALID_LINES,
                                );
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                self.exit_code = 1;
                                return Ok(true);
                            }
                        },
                    },
                    "remove-destination" => remove_dest = true,
                    "target-directory" => {
                        // The -t/--target-directory value is argv too: take
                        // it as-is (issue #555).
                        match attached.or_else(|| words.next().map(|next| next.as_str())) {
                            Some(value) => target_dir = Some(value.to_string()),
                            None => {
                                diag_option_requires_argument(&mut stderr, "cp", entry.name);
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                self.exit_code = 1;
                                return Ok(true);
                            }
                        }
                    }
                    // Every remaining table entry is
                    // decline-disposition (cp_long_option_declines):
                    // cp_declines already routed the invocation, and
                    // this fallback keeps the handler from answering
                    // a shape it does not implement.
                    _ => return Ok(false),
                }
                continue;
            }
            // Short option cluster such as -upv; -t and -S take a
            // value: the rest of the cluster when attached, else the
            // next word.
            let chars: Vec<char> = expanded[1..].chars().collect();
            let mut index = 0;
            while index < chars.len() {
                match chars[index] {
                    'r' | 'R' => recursive = true,
                    'a' => {
                        recursive = true;
                        preserve.set_all(true);
                    }
                    'n' => no_clobber = true,
                    'i' => interactive = true,
                    'v' => verbose = true,
                    'p' => {
                        preserve.mode = true;
                        preserve.times = true;
                    }
                    'u' => update_only = true,
                    // The emulation always follows links (-L is its
                    // native behavior, an honest no-op).
                    'L' => {}
                    // Decline-disposition letters (cp_declines
                    // routed the invocation); defensive fallback.
                    'f' | 'l' | 's' | 'd' | 'P' | 'Z' | 'T' => return Ok(false),
                    't' => {
                        // The -t value is argv too: take it as-is (issue #555).
                        if index + 1 < chars.len() {
                            target_dir = Some(chars[index + 1..].iter().collect());
                        } else {
                            match words.next() {
                                Some(next) => target_dir = Some(next.clone()),
                                None => {
                                    diag_short_option_requires_argument(&mut stderr, "cp", 't');
                                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                            }
                        }
                        break;
                    }
                    'S' => {
                        // Decline-disposition; skip its value
                        // defensively (rest of cluster or next word).
                        if index + 1 == chars.len() {
                            words.next();
                        }
                        break;
                    }
                    other => {
                        diag_invalid_short_option(&mut stderr, "cp", other);
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                }
                index += 1;
            }
        }

        if no_clobber {
            let _ = writeln!(
                stderr,
                "cp: warning: behavior of -n is non-portable and may change in future; use --update=none instead",
            );
        }

        // With -t DIR every operand is a source copied into DIR, so the
        // directory becomes the trailing destination operand.
        let effective: Vec<String> = match target_dir {
            Some(dir) if !operands.is_empty() => {
                let mut all = operands.clone();
                all.push(dir);
                all
            }
            _ => operands,
        };

        // GNU copy.c rejects `cp /dev/null /dev/null` as a same-file copy
        // before any data would move.
        if effective.len() == 2
            && crate::executor::path::is_shell_null_device(&effective[0])
            && crate::executor::path::is_shell_null_device(&effective[1])
        {
            let _ = writeln!(
                stderr,
                "cp: '{}' and '{}' are the same file",
                effective[0], effective[1]
            );
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }

        if effective.len() < 2 {
            let _ = match effective.last() {
                Some(last) => writeln!(
                    stderr,
                    "cp: missing destination file operand after '{}'\nTry 'cp --help' for more information.",
                    last
                ),
                None => writeln!(
                    stderr,
                    "cp: missing file operand\nTry 'cp --help' for more information.",
                ),
            };
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }

        let destination_word = &effective[effective.len() - 1];
        let destination_native =
            shell_path_to_windows(destination_word, &self.shell_state.env_vars);
        let destination_joined = self.session_path(destination_native.clone());
        // rubash#3268 (d): every operand resolves its root ONCE,
        // here at the entry — the joined path for a live cwd, the
        // birth anchor for a deleted one — and the whole engine
        // below consumes nodes under those roots, so no consumer
        // re-derives a cwd-relative spelling from the dead inode.
        let destination =
            CpNode::at_root(self.cp_operand_root(&destination_native, &destination_joined));

        // GNU null-device semantics: coreutils copy.c opens the destination
        // and the write goes nowhere, so `cp FILE /dev/null` succeeds without
        // creating anything. Windows has no device CopyFileExW can stat, so
        // model both directions explicitly.
        if effective.len() == 2 && crate::executor::path::is_shell_null_device(destination_word) {
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            self.exit_code = 0;
            return Ok(true);
        }

        if effective.len() > 2 {
            // GNU cp stats the target operand: a missing target is
            // ENOENT, but a target spelled through a regular file is
            // the walk's ENOTDIR — the classified stat keeps the two
            // apart (rubash#3416).
            if let Err(error) = destination.stat_classified() {
                let _ = writeln!(
                    stderr,
                    "cp: target '{}': {}",
                    destination_word,
                    crate::posix_errors::message(&error)
                );
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                self.exit_code = 1;
                return Ok(true);
            }
        }

        // rubash#1941: --preserve=links bookkeeping for this whole
        // invocation — the first destination each source inode was
        // copied to, so a repeat lands as a hard link to it.
        let mut link_map: CpLinkMap = std::collections::HashMap::new();
        let mut status = 0;
        for source_word in &effective[..effective.len() - 1] {
            // /dev/null as a source reads as an empty stream, so the copy
            // creates or truncates the target as an empty file (basename
            // "null" when the destination is a directory).
            if crate::executor::path::is_shell_null_device(source_word) {
                let name = source_word
                    .replace('\\', "/")
                    .rsplit('/')
                    .next()
                    .unwrap_or("null")
                    .to_string();
                let target_node = if destination.is_dir() {
                    destination.child(std::ffi::OsStr::new(&name))
                } else {
                    destination.clone()
                };
                if let Err(error) = target_node.create_empty() {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create regular file '{}': {}",
                        target_node.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                }
                continue;
            }
            let source_native = shell_path_to_windows(source_word, &self.shell_state.env_vars);
            let source_joined = self.session_path(source_native.clone());
            let source = CpNode::at_root(self.cp_operand_root(&source_native, &source_joined));

            // GNU coreutils cp.c copy_internal: an operand whose final
            // component is `.` (`src/.`, `./`, `.`) names the directory's
            // CONTENTS — dotfiles included — not the directory itself.
            // With an existing directory destination the children land
            // directly inside it instead of under a `dst/src` subdir.
            let source_names_contents = {
                let trimmed = source_word.replace('\\', "/");
                let trimmed = trimmed.trim_end_matches('/');
                trimmed == "." || trimmed.ends_with("/.")
            };
            let mut copy_units: Vec<(CpNode, String)> = Vec::new();
            if source_names_contents {
                if let Err(error) = super::copy_source::require_directory_contents_source(&source) {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: cannot stat '{}': {}",
                        source_word,
                        crate::posix_errors::message(&error)
                    );
                    continue;
                }
                if !recursive {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: -r not specified; omitting directory '{}'",
                        source_word
                    );
                    continue;
                }
                if destination.exists() && !destination.is_dir() {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: cannot overwrite non-directory '{}' with directory '{}'",
                        destination_word, source_word
                    );
                    continue;
                }
                if destination.is_dir() {
                    let mut entries = match source.read_dir_nodes() {
                        Ok(entries) => entries,
                        Err(error) => {
                            let _ = writeln!(
                                stderr,
                                "cp: cannot access '{}': {}",
                                source_word,
                                crate::posix_errors::message(&error)
                            );
                            status = 1;
                            continue;
                        }
                    };
                    entries.sort_by_key(|(name, _)| name.clone());
                    for (name, child) in entries {
                        let name_text = name.to_string_lossy().to_string();
                        copy_units.push((
                            child,
                            format!("{}/{}", source_word.trim_end_matches('/'), name_text),
                        ));
                    }
                } else {
                    copy_units.push((source.clone(), source_word.clone()));
                }
            } else {
                copy_units.push((source.clone(), source_word.clone()));
            }

            for (source, source_word) in copy_units {
                // `/dev/std*`, `/dev/fd/N` sources name a descriptor, not a
                // filesystem path: GNU copies the fd's content into a
                // regular file (cp.c copy_internal reads through the dup'd
                // descriptor), so serve the endpoint's remaining bytes.
                if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&source_word) {
                    match self.dev_fd_operand_bytes(fd) {
                        Some(bytes) => {
                            let (target, target_display) = if destination.is_dir() {
                                let leaf = source_word
                                    .replace('\\', "/")
                                    .rsplit('/')
                                    .next()
                                    .unwrap_or(&source_word)
                                    .to_string();
                                (
                                    destination.child(std::ffi::OsStr::new(&leaf)),
                                    format!("{}/{}", destination_word.trim_end_matches('/'), leaf),
                                )
                            } else {
                                (destination.clone(), destination_word.clone())
                            };
                            match target.write_bytes(&bytes) {
                                Ok(()) => {
                                    if verbose {
                                        let _ = writeln!(
                                            stdout,
                                            "{} -> {}",
                                            cp_quoted_name(&source_word),
                                            cp_quoted_name(&target_display)
                                        );
                                    }
                                }
                                Err(error) => {
                                    let _ = writeln!(
                                        stderr,
                                        "cp: cannot create regular file '{}': {}",
                                        target.display_path().display(),
                                        crate::posix_errors::message(&error)
                                    );
                                    status = 1;
                                }
                            }
                        }
                        None => {
                            let _ = writeln!(
                                stderr,
                                "cp: cannot stat '{}': No such file or directory",
                                source_word
                            );
                            status = 1;
                        }
                    }
                    continue;
                }
                let (target, target_display) = if destination.is_dir() {
                    let Some(name) = source.file_name() else {
                        let _ = writeln!(
                            stderr,
                            "cp: missing destination file operand after '{}'",
                            source_word
                        );
                        status = 1;
                        continue;
                    };
                    let leaf = name.to_string_lossy().to_string();
                    // `cp -rv src/. dst` names children 'dst/./name' — the
                    // `/.` join is part of GNU's verbose target spelling.
                    let separator = if source_names_contents { "/./" } else { "/" };
                    (
                        destination.child(&name),
                        format!(
                            "{}{}{}",
                            destination_word.trim_end_matches('/'),
                            separator,
                            leaf
                        ),
                    )
                } else {
                    (destination.clone(), destination_word.clone())
                };

                if let Err(error) = source.stat_classified() {
                    let _ = writeln!(
                        stderr,
                        "cp: cannot stat '{}': {}",
                        source_word,
                        crate::posix_errors::message(&error)
                    );
                    status = 1;
                    continue;
                }
                if source.is_dir() && !recursive {
                    let _ = writeln!(
                        stderr,
                        "cp: -r not specified; omitting directory '{}'",
                        source_word
                    );
                    status = 1;
                    continue;
                }
                if target.exists() {
                    if no_clobber {
                        continue;
                    }
                    if interactive {
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        stdout.clear();
                        stderr.clear();
                        if !cp_confirm_overwrite(&target_display) {
                            status = 1;
                            continue;
                        }
                    }
                }
                if remove_dest {
                    let _ = target.remove_file();
                }
                if update_only && target.exists() && cp_source_not_newer(&source, &target) {
                    continue;
                }

                // GNU copy.c copy_dir/copy_internal: each node
                // diagnoses its own failure — `cannot create regular
                // file` / `cannot create directory` naming THAT node —
                // and a failed tree child does not stop its siblings
                // (rubash#3635). The Err is already reported.
                let result = if source.is_dir() {
                    cp_copy_tree(&source, &target, 0, preserve, &mut link_map, &mut stderr)
                } else {
                    cp_copy_file(&source, &target, preserve, &mut link_map, &mut stderr)
                };
                match result {
                    Ok(_) => {
                        if preserve.mode || preserve.times {
                            // Tree copies apply preservation per node
                            // inside cp_copy_tree; a plain file copy is
                            // stamped here (niubash#533).
                            if !source.is_dir() {
                                cp_apply_preserved(&source, &target, preserve.mode, preserve.times);
                            }
                        } else if !source.is_dir() {
                            cp_set_modified_now(&target);
                        }
                        if !source.is_dir() {
                            cp_apply_preserved_attributes(&source, &target, preserve);
                        }
                        if verbose {
                            let _ = writeln!(
                                stdout,
                                "{} -> {}",
                                cp_quoted_name(&source_word),
                                cp_quoted_name(&target_display)
                            );
                        }
                    }
                    Err(_) => status = 1,
                }
            }
        }

        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.exit_code = status;
        Ok(true)
    }

    fn external_rm(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): -i/-I/
        // --interactive and --one-file-system are accepted by the
        // parse below but never implemented — the files are deleted
        // without the prompt GNU gives (a data-safety silent subset)
        // or the filesystem boundary GNU honors. Those shapes
        // decline to the real binary (rm_declines); the emulation
        // keeps the forms it evaluates exactly.
        if rm_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        // GNU rm (coreutils rm.c): -r/-R/--recursive removes directories,
        // -d/--dir removes empty ones, and a directory operand without
        // either is an error — never an implicit recursion. -f ignores
        // failures for NONEXISTENT operands only; every other failure keeps
        // its diagnostic and status 1. Options accept the `--` terminator
        // and may follow operands (argv permutation in getopt_long).
        let mut force = false;
        let mut recursive = false;
        let mut remove_empty_dir = false;
        let mut verbose = false;
        // coreutils rm.c: --preserve-root is the default; the
        // failsafe it arms is applied per operand below (rubash#1847).
        let mut preserve_root = true;
        let mut no_more_options = false;
        let mut operands: Vec<&str> = Vec::new();
        // coreutils diagnostics are the emulated command's own stderr
        // (rubash#1846): they go through the command's redirections
        // via write_buffered_builtin_output, never straight to the
        // terminal with eprintln!. GNU's getopt failure is terminal:
        // the first bad option prints its line plus the Try line and
        // the invocation ends before any operand is touched, so the
        // error arms below flush this buffer and return at once.
        let mut stderr: Vec<u8> = Vec::new();

        for word in cmd.words.iter().skip(1) {
            // argv as-is — no second expand_word pass (issue #555, see
            // external_mkdir): a quoted '$FIX/r' must fail on the literal
            // name, never remove the expanded neighbor.
            let expanded = word.as_str();
            if no_more_options || expanded == "-" || !expanded.starts_with('-') {
                operands.push(expanded);
                continue;
            }
            if expanded == "--" {
                no_more_options = true;
                continue;
            }
            if let Some(long) = expanded.strip_prefix("--") {
                let (typed, attached) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let entry = match resolve_long_option(typed, RM_LONG_OPTIONS) {
                    LongResolution::Matched(entry) => entry,
                    LongResolution::Abbreviated(entry) => {
                        // `rm: you may not abbreviate the
                        // --no-preserve-root option` — bare, no Try
                        // line (coreutils 9.4, measured).
                        writeln!(
                            stderr,
                            "rm: you may not abbreviate the --{} option",
                            entry.name
                        )?;
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Unknown => {
                        diag_unrecognized_option(&mut stderr, "rm", expanded);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Ambiguous(candidates) => {
                        diag_ambiguous_option(&mut stderr, "rm", expanded, &candidates);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                };
                // rubash#1946: a no-argument option given `=value`
                // (--preserve-root is Optional-arg, exempt here; its
                // value carries its own diagnostic below).
                if entry.arg == LongArg::NoArg && attached.is_some() {
                    diag_option_no_argument_allowed(&mut stderr, "rm", entry.name);
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
                match entry.name {
                    // The real binary owns these two texts.
                    "help" | "version" => return Ok(false),
                    "force" => force = true,
                    "recursive" => recursive = true,
                    "dir" => remove_empty_dir = true,
                    "verbose" => verbose = true,
                    // Decline-disposition (rm_declines routed the
                    // invocation); defensive fallback.
                    "interactive" | "one-file-system" => return Ok(false),
                    // getopt_long declares --preserve-root with an
                    // optional argument whose only accepted value is
                    // `all`; any other attached value is its own
                    // diagnostic with no Try line (coreutils 9.4).
                    "preserve-root" => match attached {
                        None | Some("all") => preserve_root = true,
                        Some(other_value) => {
                            writeln!(
                                stderr,
                                "rm: unrecognized --preserve-root argument: '{other_value}'"
                            )?;
                            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        }
                    },
                    "no-preserve-root" => preserve_root = false,
                    _ => unreachable!("the resolver only returns table names"),
                }
                continue;
            }
            for flag in expanded[1..].chars() {
                match flag {
                    'f' => force = true,
                    'r' | 'R' => recursive = true,
                    'd' => remove_empty_dir = true,
                    'v' => verbose = true,
                    // Prompting needs the interactive input path; the option
                    // is accepted so -i/-I never deletes a literal `-i`.
                    'i' | 'I' => {}
                    other => {
                        writeln!(stderr, "rm: invalid option -- '{other}'")?;
                        writeln!(stderr, "Try 'rm --help' for more information.")?;
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                }
            }
        }

        if operands.is_empty() {
            // POSIX / GNU coreutils `rm`: `-f` / `--force` with no operands
            // succeeds silently (exit 0). Required by autoconf's configure
            // sanity check (`rm -f` / `rm -fr` with no arguments; niubash#1291).
            if force {
                self.exit_code = 0;
                return Ok(true);
            }
            writeln!(stderr, "rm: missing operand")?;
            writeln!(stderr, "Try 'rm --help' for more information.")?;
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }

        let mut status = 0;
        let mut stdout = Vec::new();
        // The root the preserve-root failsafe protects: the shell
        // namespace's own `/` mapping (the payload root on Windows,
        // the filesystem root elsewhere).
        let root_target = self.session_path(shell_path_to_windows("/", &self.shell_state.env_vars));
        // rubash#3276: the preserve-root guard's target root as a
        // node — an anchor-rooted operand's verdict compares
        // (dev, ino) against it, the identity the string
        // canonicalize cannot reach through a dead component.
        let root_native = shell_path_to_windows("/", &self.shell_state.env_vars);
        let root_joined = self.session_path(root_native.clone());
        let root_node = CpNode::at_root(self.cp_operand_root(&root_native, &root_joined));
        for expanded in operands {
            let target =
                self.session_path(shell_path_to_windows(expanded, &self.shell_state.env_vars));
            // rubash#3276: the operand root resolves ONCE here,
            // through the same convergence as emulated cp
            // (cp_operand_root) — under a deleted session cwd the
            // guards and the removal below walk from the cwd
            // anchor's inode, so `../f` unlinks the real parent
            // file while a name inside the dead directory itself
            // keeps the kernel's ENOENT.
            let native = shell_path_to_windows(expanded, &self.shell_state.env_vars);
            let joined = self.session_path(native.clone());
            let node = CpNode::at_root(self.cp_operand_root(&native, &joined));
            // coreutils rm.c (niubash#534 wording residual): a recursive
            // removal whose operand's last component is `.` or `..` is
            // refused outright — `refusing to remove '.' or '..' directory:
            // skipping '<operand>'`, status 1 — instead of attempting the
            // removal and reporting the OS error (rubash answered
            // "No such file or directory"). The refusal fires only when the
            // operand resolves to an existing directory: a missing `foo/.`
            // keeps the plain existence error (or the -f silence) GNU
            // gives it, and without -r the operand still earns the plain
            // `Is a directory` refusal.
            if recursive
                && rm_operand_is_dot_or_dotdot(expanded)
                && node.stat().is_ok_and(|meta| meta.is_dir)
            {
                status = 1;
                writeln!(
                    &mut stderr,
                    "rm: refusing to remove '.' or '..' directory: skipping '{expanded}'"
                )?;
                continue;
            }
            // coreutils remove.c preserve-root failsafe (rubash#1847):
            // a recursive removal whose operand IS the root directory
            // is refused before anything is touched; the remaining
            // operands still run and the status is 1. The dot/dotdot
            // refusal above pre-empts the spellings whose last
            // component is `.`/`..` (GNU's order — `/.`, `/tmp/..`
            // get the refusing line, not this one), so the guard
            // sees the bare-root spellings and root symlink shapes.
            if recursive
                && preserve_root
                && (if node.is_at_root() {
                    rm_node_resolves_to_root(&node, &root_node)
                } else {
                    rm_operand_resolves_to_root(&target, &root_target)
                })
            {
                status = 1;
                let shown = rm_root_display_name(expanded);
                if shown == "/" {
                    writeln!(
                        &mut stderr,
                        "rm: it is dangerous to operate recursively on '/'"
                    )?;
                } else {
                    writeln!(
                        &mut stderr,
                        "rm: it is dangerous to operate recursively on '{shown}' (same as '/')"
                    )?;
                }
                writeln!(
                    &mut stderr,
                    "rm: use --no-preserve-root to override this failsafe"
                )?;
                continue;
            }
            let result = match node.symlink_stat() {
                Ok(metadata) if metadata.is_symlink => {
                    // A symlink operand names the link itself; GNU
                    // unlinks it and never touches the target. Windows
                    // removes a DIRECTORY symlink with RemoveDirectory
                    // (DeleteFile refuses it), hence remove_dir there;
                    // on unix unlink serves every link — remove_dir
                    // on a link path is ENOTDIR, which -f then
                    // swallowed, leaving `rm -rf dirlink` a silent
                    // no-op (rubash#1847 boundary shape).
                    if cfg!(windows) && node.is_dir() {
                        node.remove_dir()
                    } else {
                        node.remove_file()
                    }
                }
                Ok(metadata) if metadata.is_dir => {
                    if recursive {
                        node.remove_dir_all()
                    } else if remove_empty_dir {
                        // gnulib remove.c reports a -d failure by the
                        // directory's contents, not by rmdir's errno:
                        // a non-empty directory is always "Directory
                        // not empty", while a bare rmdir on the root
                        // directory itself reports EBUSY (rubash#1847).
                        node.remove_dir().map_err(|error| {
                            if node
                                .read_dir_nodes()
                                .is_ok_and(|entries| !entries.is_empty())
                            {
                                io::Error::new(
                                    io::ErrorKind::DirectoryNotEmpty,
                                    "Directory not empty",
                                )
                            } else {
                                error
                            }
                        })
                    } else {
                        status = 1;
                        writeln!(
                            &mut stderr,
                            "rm: cannot remove '{expanded}': Is a directory"
                        )?;
                        continue;
                    }
                }
                Ok(_) => node.remove_file(),
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => {
                    if verbose {
                        writeln!(&mut stdout, "removed '{expanded}'")?;
                    }
                }
                // GNU rm -f removes the "did not exist" diagnostic; it is
                // not a license to hide a failed removal. gnulib remove.c
                // counts ENOTDIR with ENOENT there (`rm -rf f/.` on a
                // regular file f is silent, status 0 — niubash#534).
                Err(error)
                    if force
                        && (error.kind() == io::ErrorKind::NotFound
                            || error.kind() == io::ErrorKind::NotADirectory
                            || (cfg!(windows)
                                && contains_windows_forbidden_posix_filename_char(expanded))) => {}
                Err(error) => {
                    status = 1;
                    let message = if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                    ) || (cfg!(windows)
                        && contains_windows_forbidden_posix_filename_char(expanded))
                    {
                        "No such file or directory".to_string()
                    } else if cfg!(windows) && error.raw_os_error() == Some(145) {
                        "Directory not empty".to_string()
                    } else {
                        crate::posix_errors::message(&error)
                    };
                    writeln!(&mut stderr, "rm: cannot remove '{expanded}': {message}")?;
                }
            }
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.exit_code = status;
        Ok(true)
    }

    fn external_rmdir(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): this emulation
        // is a stub, not a subset — it treats every option as an
        // operand, swallows every failure, and always exits 0, so
        // `rmdir missing && ...` takes the success branch GNU never
        // takes and `rmdir -p a/b/c` leaves the ancestors behind.
        // There is no shape it evaluates exactly, so every invocation
        // declines to the real binary (dispatch reaches this handler
        // only when the name resolved in PATH, rubash#1545). The
        // #555 invariant is preserved by construction: the operand
        // text reaches the real rmdir exactly as expanded once by
        // the simple-command executor.
        let _ = cmd;
        Ok(false)
    }

    fn external_cat(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#415: GNU cat parses its whole option surface (getopt_long
        // with argv permutation) before opening anything — a usage error
        // reports `cat: invalid option -- 'Z'' + the Try line and exits 1
        // with NO output, even when operands exist (`cat f -Z', WSL 9.4
        // probe perm.sh). --help/--version print the real binary's own
        // text, so they fall through to the PATH subprocess.
        let parsed = match parse_cat_argv(cmd) {
            CatParsed::HelpOrVersion => return Ok(false),
            CatParsed::Usage(message) => {
                let mut stderr = Vec::new();
                stderr.extend_from_slice(message.as_bytes());
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                self.exit_code = 1;
                return Ok(true);
            }
            CatParsed::Options { options, operands } => (options, operands),
        };
        let (options, operands) = parsed;
        // GNU shell_execve (execute_cmd.c) hands execve the command word
        // as typed for argv[0], and coreutils' program_name prints it —
        // `/bin/cat` diagnostics carry `/bin/cat:`, `cat` carries `cat:`
        // (rubash#3315).
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        let filter = |data: &[u8]| -> Vec<u8> { cat_format(data, &options) };
        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) == 0 {
                let target = self.expand_redirect_target(redirect);
                if let Some(fd) = redirect_target_fd(&target) {
                    if let Some(FdReadEndpoint::CoprocStdout { fd: pipe, .. }) =
                        self.fd_table.read_endpoint(fd)
                    {
                        // Drain the coproc's stdout pipe through the slot's
                        // real HANDLE (BROKEN_PIPE maps to EOF in read_some).
                        let mut input = Vec::new();
                        loop {
                            match crate::fd::read_some(pipe.handle, 8192) {
                                Ok(buf) if buf.is_empty() => break,
                                Ok(buf) => input.extend_from_slice(&buf),
                                Err(_) => break,
                            }
                        }
                        self.fd_table.close_input(fd);
                        self.write_cat_output(cmd, &filter(&input))?;
                        self.exit_code = 0;
                        return Ok(true);
                    }
                }
            }
        }

        // rubash#4640: this arm is the stdin-ONLY face (no operands —
        // `cat <<E > out`). With file operands GNU cat reads them in
        // order and serves `-' from the heredoc at its position (the
        // autoconf shape `cat confdefs.h - <<_ACEOF >conftest.$ac_ext`),
        // so the command must fall through to the operand loop below:
        // handling a `>`/`>>` target here wrote the heredoc body alone
        // and dropped the operands — exit 0, silent data loss that broke
        // every autoconf configure check. GNU anchors: the heredoc is
        // bound to fd 0 like any input (redir.c:423
        // here_document_to_fd) and the command's own `> file` is opened
        // by its redirect list (redir.c:237 do_redirections); neither
        // changes coreutils cat.c's operand loop.
        if cmd.heredoc.is_some() && operands.is_empty() {
            let input = self.stdin_string_for_command_mut(cmd).unwrap_or_default();
            let output =
                filter(&crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input));
            if let Some(redirect) = &cmd.append {
                if self.injected_redirect_fd_is_bound(redirect, 1) {
                    self.write_cat_output(cmd, &output)?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                let target = self.expand_redirect_target(redirect);
                // /dev/std*, /dev/fd/N aliases resolve as a dup of the
                // aliased fd (write_dev_stdio_redirect_output) — reopening
                // the alias as a literal path hit CONOUT$ and failed with
                // Permission denied under a redirected stderr (rubash#216).
                if let Some(result) =
                    self.write_dev_stdio_redirect_output(&target, &output, true, true)
                {
                    result?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                let mut file = open_redirect_append(
                    &self.session_path(self.redirect_target_filesystem_path_for_write(&target)),
                )?;
                file.write_all(&output)?;
                self.exit_code = 0;
                return Ok(true);
            }

            if let Some(redirect) = &cmd.redirect_out {
                // GNU redir.c: all `>` redirects open in order (each file
                // created/truncated); only the last receives output (rubash#1392).
                let mut seen_last = false;
                for r in cmd.redirects.iter().rev() {
                    if !matches!(
                        r.kind,
                        crate::parser::RedirectKind::Output
                            | crate::parser::RedirectKind::ClobberOutput
                    ) {
                        continue;
                    }
                    if r.fd.unwrap_or(1) != 1 {
                        continue;
                    }
                    if seen_last {
                        let t = self.expand_redirect_target(r);
                        if crate::executor::execution_misc::redirect_target_fd(&t).is_none()
                            && !t.starts_with("<(")
                            && !t.starts_with(">(")
                        {
                            let _ = self.create_redirect_output_for(Some(r), &t, r.clobber);
                        }
                    } else {
                        seen_last = true;
                    }
                }
                let target = self.expand_redirect_target(redirect);
                if self.injected_redirect_fd_is_bound(redirect, 1) {
                    self.write_cat_output(cmd, &output)?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                if crate::executor::execution_misc::is_closed_redirect_target(&target) {
                    return Err(self.fail_cat_closed_stdout(cmd));
                }
                // rubash#3980: `>&N` dup2 face before the alias face —
                // see write_cat_dup_fd_output.
                if let Some(result) = self.write_cat_dup_fd_output(cmd, &target, &output) {
                    result?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                if let Some(result) =
                    self.write_dev_stdio_redirect_output(&target, &output, false, redirect.clobber)
                {
                    result?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                // rubash#4138: adopt the retained walk's parked open
                // for this entry before re-opening by path. The
                // emulation layer's retained walk already performed
                // the entry's one open (GNU redir.c do_redirections
                // opens each entry exactly once); under `set -C` the
                // path re-open's O_EXCL then judges the file that
                // very open created and refuses a target that did
                // not exist before the command (`cat <<EOF > new`
                // failed rc=1 and left the walk's empty file). The
                // sibling writers (write_cat_output, open_cat_
                // output_sink) already adopt through
                // take_parked_output_mirror; this heredoc arm kept
                // the pre-#3875 re-open shape.
                let file = match self.take_parked_output_mirror(cmd, &target) {
                    Some(file) => file,
                    None => {
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?
                    }
                };
                crate::fd::write_redirect_file_all(&file, &output)?;
                self.exit_code = 0;
                return Ok(true);
            }
        }

        // GNU cat: when file operands are present, read from them. Only fall
        // through to stdin when there are no file operands. This matters after
        // `exec 0</dev/null` which stores empty bytes in fd 0: without this
        // ordering, `cat file` would see the empty stdin and return early
        // instead of reading the file operand.
        if !operands.is_empty() {
            let mut output = Vec::new();
            // rubash#1371: operand diagnostics ACCUMULATE here and are
            // emitted together with the output at the end of the loop.
            // Flushing each diagnostic mid-loop through
            // write_buffered_builtin_output applied the command's
            // redirects once (creating `f` for `>f 2>&1` and landing the
            // text there), after which write_cat_output re-created /
            // truncated the same target for the (empty) stdout — the
            // diagnostic was silently lost. GNU opens the redirects
            // once, before cat runs; one combined emit reproduces that.
            let mut diagnostics: Vec<u8> = Vec::new();
            // GNU cat.c: operand failures (missing file, input==output)
            // print a diagnostic and set exit 1 but do NOT stop the loop —
            // later operands are still processed.
            let mut status = 0;
            // A `-' operand is stdin at that position; the first one
            // drains the source, later ones see EOF (GNU cat.c reads
            // stdin once — shared file offset).
            let mut stdin_remaining: Option<Vec<u8>> = None;
            // rubash#4640: whether a SUCCESSFUL drain has happened. GNU
            // reads fd 0 through one shared offset, so a later `-'
            // operand stands at EOF and serves nothing; only a read
            // FAILURE is per-operand (each `-' on a closed or EISDIR
            // fd 0 reports again, #1102/#2101 shapes). Tracked beside
            // stdin_remaining because the take() below consumes the
            // buffer — keying the re-drain on `stdin_remaining.is_none()`
            // re-served an in-memory source (a heredoc body printed once
            // per `-') instead of standing at EOF.
            let mut stdin_drained = false;
            // rubash#1952: a streamed procsub operand (see the dev-fd
            // arm below) writes through ONE output sink kept alive
            // until the finish emit — the finish must append the
            // accumulated remainder to the same sink instead of
            // re-creating (truncating) the target via write_cat_output.
            let operand_count = operands.len();
            let mut operand_index = 0usize;
            let mut procsub_sink: Option<crate::fd::RedirectFile> = None;
            let mut procsub_streamed = false;
            for word in operands {
                operand_index += 1;
                // cmd.words are the already-expanded argv: the simple-command
                // executor ran each word through expand_command_words once
                // (execute_cmd.c execute_disk_command -> expand_words), which
                // performs quote removal — a single-quoted/escaped operand
                // like '$FIX/c' or \$FIX/c arrives with its quotes gone and a
                // LIVE-looking `$`. Re-running expand_word here is a second
                // expansion pass that re-scans that literal text and silently
                // opens a different file (issue #511). Use the argv as-is;
                // same rule as external_sed (rubash#177).
                let target = word.as_str();
                if target == "-" {
                    if !stdin_drained {
                        if self.cat_stdin_closed(cmd) {
                            // rubash#1102: `cat -` on a closed fd 0 — the
                            // read fails EBADF (see fail text in
                            // report_cat_closed_stdin). A failed read is
                            // per-operand: stdin_drained stays false so a
                            // later `-' reports again (GNU cat.c reads and
                            // fails per operand on the shared fd).
                            self.report_cat_closed_stdin(cmd)?;
                            status = 1;
                            stdin_remaining = Some(Vec::new());
                        } else if options.identity() && self.cat_stdin_is_real_process_stdin(cmd) {
                            // rubash#415 (CI coproc.tests hang): GNU cat streams
                            // stdin as chunks arrive (cat.c byte-copy loop); a
                            // buffered drain deadlocks interactive producers —
                            // coproc.tests runs `coproc { cat - ; }`, writes,
                            // reads the echo back, and closes the writer much
                            // later. With identity options and the REAL process
                            // stdin, flush what earlier operands collected and
                            // stream; in-memory sources and formatting keep the
                            // buffered drain (bounded, no cross-process wait).
                            if !output.is_empty() {
                                self.write_cat_output(cmd, &filter(&output))?;
                                output.clear();
                            }
                            self.stream_cat_stdin_operand(cmd)?;
                            stdin_drained = true;
                            stdin_remaining = Some(Vec::new());
                        } else {
                            stdin_remaining = Some(self.cat_stdin_operand_bytes(cmd));
                            // rubash#2101: the operand drain recorded
                            // a hard read error — a directory bound to
                            // fd 0 reads EISDIR, and GNU's cat reports
                            // it for the `-` operand, sets status 1,
                            // and continues with the next operand
                            // (cat.c). Per-operand like the closed fd
                            // above: a later `-' re-reads (and re-reports).
                            if let Some(message) = self.fd_table.read_error.take() {
                                writeln!(&mut diagnostics, "{prog}: -: {message}")?;
                                status = 1;
                            } else {
                                // Clean drain: the shared offset stands
                                // at EOF — a later `-' serves nothing
                                // (rubash#4640).
                                stdin_drained = true;
                            }
                        }
                    }
                    if let Some(bytes) = stdin_remaining.take() {
                        output.extend(bytes);
                    }
                    continue;
                }
                // `/dev/std*`, `/dev/fd/N`, `/proc/self/fd/N`: for stream
                // endpoints GNU's open attaches to the descriptor — the
                // in-process equivalent reads the fd endpoint's remaining
                // bytes (shared offset); a regular-file endpoint re-opens
                // fresh and serves the whole file (rubash#2256, inside
                // dev_fd_operand_bytes / dev_fd_operand_live_file).
                if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(target) {
                    // rubash#1952: an identity cat over a live File
                    // endpoint (a process substitution's pipe, a FIFO)
                    // streams chunk-wise as bytes arrive — GNU cat.c's
                    // byte-copy loop over the dup'd descriptor. The
                    // buffered serve below drains the endpoint whole,
                    // which starves on a non-terminating producer.
                    // Formatting options keep the buffered serve (their
                    // state spans the whole stream — see
                    // stream_inherited_cat). The stream is taken only
                    // for the LAST operand with no diagnostics pending:
                    // earlier output flushes into the sink in order,
                    // and nothing buffered can follow the stream, so
                    // the finish emit stays a pure append.
                    if options.identity()
                        && fd >= 3
                        && operand_index == operand_count
                        && diagnostics.is_empty()
                    {
                        if let Some(file) = self.dev_fd_operand_live_file(cmd, fd) {
                            if procsub_sink.is_none() && !procsub_streamed {
                                procsub_sink = self.open_cat_output_sink(cmd)?;
                            }
                            if !output.is_empty() {
                                match procsub_sink.as_mut() {
                                    Some(sink_file) => {
                                        crate::fd::write_redirect_file_all(
                                            sink_file,
                                            &filter(&output),
                                        )?;
                                    }
                                    None => {
                                        self.write_cat_output(cmd, &filter(&output))?;
                                    }
                                }
                                output.clear();
                            }
                            self.stream_cat_file_operand(cmd, &file, &mut procsub_sink)?;
                            procsub_streamed = true;
                            continue;
                        }
                    }
                    match self.dev_fd_operand_bytes_for_command(cmd, fd) {
                        Some(read) if read.stdout_file && !read.bytes.is_empty() => {
                            // GNU cat.c: input resolves to the file fd 1
                            // writes to — report and skip it. Bare, like
                            // every cat diagnostic (rubash#1596).
                            writeln!(
                                &mut diagnostics,
                                "{prog}: {}: input file is output file",
                                target
                            )?;
                            status = 1;
                            continue;
                        }
                        Some(read) => output.extend(read.bytes),
                        None => {
                            // GNU cat.c reports its own errors bare, with
                            // no shell diagnostic prefix (rubash#1309).
                            // rubash#2276: when the alias layer refuses
                            // the spelling-open (a socket endpoint), the
                            // reason is its ENXIO, not ENOENT.
                            let reason =
                                match crate::executor::dev_fd_operands::dev_operand_fd(target)
                                    .and_then(|fd| self.fd_alias_spelling_open_error(fd))
                                {
                                    Some(error) => crate::posix_errors::message(&error),
                                    None => "No such file or directory".to_string(),
                                };
                            writeln!(&mut diagnostics, "{prog}: {}: {}", target, reason)?;
                            status = 1;
                        }
                    }
                    continue;
                }
                // Q11 /proc P1 (docs/proc-vfs-plan.md hook B2): synthetic
                // files are served before the filesystem.
                if let Some(bytes) = crate::special_paths::synthetic_proc_content(target) {
                    output.extend(bytes);
                    continue;
                }
                // SyntheticLink (rubash#1900): exe/cwd operands read
                // through the resolved target (session cwd for
                // self/cwd, per the G-02 anchoring); errors keep the
                // bare GNU cat diagnostic shape used below.
                if let Some(link) = {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                } {
                    match fs::read(&link.native) {
                        Ok(bytes) => output.extend(bytes),
                        Err(error) => {
                            // rubash#2027: the operand renders through GNU
                            // cat's quotef and the reason keeps the real
                            // errno mapping (including the Windows
                            // reserved-name to ENOENT inference).
                            writeln!(
                                &mut diagnostics,
                                "{prog}: {}: {}",
                                super::command_substitution::gnu_cat_quoted_operand(target),
                                crate::posix_errors::path_strerror(target, &error)
                            )?;
                            status = 1;
                        }
                    }
                    continue;
                }
                // niubash#177: resolve through the operand form so a
                // virtual-root file operand that exists only under its
                // `.exe` spelling (`/usr/bin/seq`) opens here exactly as it
                // would in a spawned cat.exe (same exists-first rule as the
                // argv funnel). `<(cmd)` carrier paths exist, so the
                // resolver keeps them byte-identical for procsub_stream_take.
                // G-02: cat is emulated in-process here (not spawned),
                // so a relative operand must anchor at the session cwd
                // itself; procsub carrier paths are absolute and pass
                // through unchanged.
                let native = crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                );
                let win = self.session_path(native.clone());
                // rubash#1903: a WinuxCmd fifo marker operand is the
                // read side of the named-pipe rendezvous, not a file
                // holding the marker bytes — WinuxCmd's own cat
                // bridges its operand the same way (file_io), and the
                // issue's repro (`echo hi > f & cat f`) reads through
                // whichever cat the ecosystem resolves, so the
                // emulated reader must meet the writer here. Buffered
                // like this handler's other operand serves: the read
                // runs to the writer's EOF, which is the fifo's own
                // close semantics.
                #[cfg(windows)]
                if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&win) {
                    let read = crate::winuxcmd_fifo::open_winuxcmd_fifo_read(&win, &|| {
                        crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
                    })
                    .and_then(|mut file| {
                        use std::io::Read;
                        let mut bytes = Vec::new();
                        file.read_to_end(&mut bytes).map(|_| bytes)
                    });
                    match read {
                        Ok(bytes) => output.extend(bytes),
                        Err(error) => {
                            writeln!(
                                &mut diagnostics,
                                "{prog}: {}: {}",
                                target,
                                crate::posix_errors::message(&error)
                            )?;
                            status = 1;
                        }
                    }
                    continue;
                }
                // rubash#4175: GNU cat.c — an operand naming the file
                // fd 1 writes to is refused, never served. This bites
                // hardest under an exec-persisted stdout: the serve
                // below reads the whole file and the finish emit
                // writes it back onto itself (the file doubles), where
                // a spawned cat fstats its inherited fd 1 and reports
                // the collision. The /dev/fd face above judges by
                // binding; plain operands judge by filesystem
                // identity (cat_operand_is_output_file). Bare, like
                // every cat diagnostic (rubash#1596).
                if self.cat_operand_is_output_file(cmd, &win) {
                    writeln!(
                        &mut diagnostics,
                        "{prog}: {}: input file is output file",
                        target
                    )?;
                    status = 1;
                    continue;
                }
                // `<(cmd)` carrier path: the word names a draining stream —
                // serve the shared remainder (subst.c:7143).
                // rubash#3198: the plain read goes through the cwd
                // anchor (read_session_anchored) — this face runs
                // in-process, so without it a relative operand that
                // escapes a DELETED session cwd via `..` dies on the
                // joined path string where a spawned cat (fchdir'd
                // onto the anchor inode) reads it fine.
                let read = match self.procsub_stream_take(&win) {
                    Some(bytes) => Ok(bytes),
                    None => self.read_session_anchored(&native, &win),
                };
                match read {
                    Ok(bytes) => output.extend(bytes),
                    Err(error) => {
                        // GNU cat.c: cat reports its own operand errors
                        // bare — `cat: <file>: <strerror>` with the REAL
                        // strerror and no shell diagnostic prefix. The
                        // discarded error flattened EACCES/EISDIR to a
                        // blanket ENOENT text behind the script prefix
                        // (rubash#1309). rubash#2027: the operand itself
                        // renders through GNU cat's quotef (coreutils
                        // `error (0, errno, "%s", quotef (name))`), so
                        // `cat '<(echo hi)'` reports
                        // `cat: '<(echo hi)': No such file or directory`,
                        // and the reason keeps the real-errno mapping —
                        // on Windows a name bearing the reserved `<`/`>`
                        // bytes can never exist, so the invalid-name
                        // rejection reads ENOENT exactly like the Unix
                        // lookup failure it stands in for.
                        writeln!(
                            &mut diagnostics,
                            "{prog}: {}: {}",
                            super::command_substitution::gnu_cat_quoted_operand(target),
                            crate::posix_errors::path_strerror(target, &error)
                        )?;
                        status = 1;
                    }
                }
            }
            let output = filter(&output);
            if diagnostics.is_empty() {
                if procsub_streamed {
                    // rubash#1952: the streamed operand already wrote
                    // through the sink; append the (normally empty)
                    // remainder there — write_cat_output would
                    // re-create and truncate the target.
                    match procsub_sink.as_mut() {
                        Some(sink_file) => crate::fd::write_redirect_file_all(sink_file, &output)?,
                        None => self.write_cat_output(cmd, &output)?,
                    }
                } else {
                    self.write_cat_output(cmd, &output)?;
                }
            } else {
                // rubash#1371: ONE emit for both streams so the ordered
                // redirect walk opens each target exactly once — with
                // `>f 2>&1` the diagnostic lands in f alongside the
                // output instead of being truncated away by a second
                // open (see the accumulator note above).
                self.write_buffered_builtin_output(cmd, &output, &diagnostics)?;
            }
            self.exit_code = status;
            return Ok(true);
        }

        // rubash#1102: no operands and fd 0 is closed — GNU cat's read
        // fails EBADF (the string funnel models closed as empty, which
        // would silently exit 0).
        if self.cat_stdin_closed(cmd) {
            self.report_cat_closed_stdin(cmd)?;
            self.exit_code = 1;
            return Ok(true);
        }

        // rubash#3792: no operands and fd 0 is a `<&N` dup of a
        // write-only fd — GNU cat's read fails EBADF. The text
        // channel declined above (it serves no bytes for a dup of a
        // write-only description), and the plain-stdin fall-through
        // below would otherwise read the pipe/process stdin or
        // decline to a spawn that no longer exists on this path.
        // The check sits beside the closed-stdin check, before any
        // stdin serve, so a pipeline stage's FUNCTION_STDIN never
        // pre-empts it.
        if self.cat_stdin_write_only_dup_source(cmd).is_some() {
            self.report_cat_write_only_dup_stdin(cmd)?;
            self.exit_code = 1;
            return Ok(true);
        }

        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
            self.write_cat_output(
                cmd,
                &filter(&crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input)),
            )?;
            self.exit_code = 0;
            return Ok(true);
        }

        // No operands: plain stdin shapes (the operand loop above already
        // returned). This block keeps the original cascade order.
        {
            if let Some(input) = self.read_function_stdin('\0', None, false, false, false) {
                self.write_cat_output(
                    cmd,
                    &filter(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input),
                    ),
                )?;
                self.exit_code = 0;
                return Ok(true);
            }
            if cmd.redirect_in.is_none() && cmd.heredoc.is_none() && cmd.here_string.is_none() {
                // fd 0 may carry a real/virtual endpoint from a compound
                // redirect (`{ cat; } <&3`) — GNU reads fd 0 directly.
                if !matches!(
                    self.fd_table.read_endpoint(0),
                    None | Some(FdReadEndpoint::InheritedProcessStdin)
                ) {
                    if let Some(bytes) = self.fd_table.read_all_bytes(0) {
                        // rubash#2101: the drain recorded a hard read
                        // error (a directory bound to fd 0 reads
                        // EISDIR) — GNU's cat reports it for the
                        // implicit `-` and fails (cat.c), it does not
                        // exit 0 on the empty read.
                        if let Some(message) = self.fd_table.read_error.take() {
                            let mut stderr = Vec::new();
                            writeln!(&mut stderr, "{prog}: -: {message}")?;
                            self.write_buffered_builtin_output(cmd, &filter(&bytes), &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        }
                        self.write_cat_output(cmd, &filter(&bytes))?;
                        self.exit_code = 0;
                        return Ok(true);
                    }
                }
            }
            if cmd.redirect_in.is_none()
                && cmd.heredoc.is_none()
                && cmd.here_string.is_none()
                && self
                    .shell_state
                    .env_vars
                    .get(INHERIT_PROCESS_STDIN)
                    .map(String::as_str)
                    == Some("1")
            {
                return self.stream_inherited_cat(cmd, &options);
            }
            Ok(false)
        }
    }

    /// True when cat's stdin source is a CLOSED fd 0 (rubash#1102): the
    /// command's own `<&-`/`0<&-`, or an `exec <&-` earlier in the stage
    /// left a closed entry in the fd table. Heredocs/here-strings are
    /// bodies, not descriptors, and never count as closed.
    fn cat_stdin_closed(&self, cmd: &CommandNode) -> bool {
        if cmd.heredoc.is_some() || cmd.here_string.is_some() {
            return false;
        }
        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) != 0 {
                return false;
            }
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) {
                return true;
            }
            // rubash#2503: a dup winner whose SOURCE descriptor is
            // closed in the table reads a closed stdin too. The
            // redirect layer only lets the SELF-dup through (GNU
            // redir.c:1151 gates the dup2 on redir_fd != redirector;
            // a non-self dup of a closed fd fails the redirection
            // upstream and the emulation never runs), so a closed
            // source here is exactly that surviving self-dup.
            if let Some((source, _)) =
                crate::executor::execution_misc::redirect_target_fd_and_move(&target)
            {
                return self.fd_table.is_closed(source);
            }
            return false;
        }
        if matches!(
            super::shell_options::fd0_stdin_redirect_winner(cmd),
            Some(crate::parser::RedirectKind::CloseInput)
        ) {
            return true;
        }
        self.fd_table.is_closed(0)
    }

    /// rubash#3792: the fd-0 stdin winner is a `<&N` dup of a fd that is
    /// open WRITE-only (no read endpoint, but a live write endpoint —
    /// `exec 3>f`). GNU dup2'd that descriptor onto fd 0 (redir.c:1193),
    /// so cat's own reads fail EBADF. Only the dup SPELLING counts: an
    /// fd-alias path spelling (`< /dev/fd/N`) is an open over the alias
    /// layer (#1963) and reads the target fine. An in-list source
    /// (`cmd 3>f1 <&3`) is not covered — the ambient table holds no
    /// binding for it yet; see REPORT.
    fn cat_stdin_write_only_dup_source(&self, cmd: &CommandNode) -> Option<u32> {
        if let Some(winner) = super::shell_options::fd0_stdin_redirect_winner(cmd) {
            if !matches!(winner, crate::parser::RedirectKind::DuplicateInput) {
                return None;
            }
        }
        let redirect = cmd.redirect_in.as_ref()?;
        if redirect.fd.unwrap_or(0) != 0
            || !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
        {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        if !target.starts_with('&') {
            return None;
        }
        let (source, _) = crate::executor::execution_misc::redirect_target_fd_and_move(&target)?;
        if self.fd_table.read_endpoint(source).is_some() {
            return None;
        }
        if self.fd_table.write_endpoint(source).is_some() {
            return Some(source);
        }
        None
    }

    /// GNU coreutils cat on a dup'd write-only stdin (cat.c): the read
    /// fails EBADF and cat reports exactly ONE line. The close of
    /// standard input succeeds on a write-only descriptor, unlike the
    /// closed-stdin face below, whose failing close earns a second
    /// line. The line is cat's OWN stderr, written bare (rubash#1596 /
    /// rubash#1309: no shell envelope).
    fn report_cat_write_only_dup_stdin(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        let mut stderr = Vec::new();
        writeln!(&mut stderr, "{prog}: -: Bad file descriptor")?;
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(())
    }

    /// GNU coreutils cat on a closed stdin (cat.c): the read fails and the
    /// close of standard input fails too — two diagnostics, and the caller
    /// sets exit status 1. The lines are cat's OWN stderr, written bare:
    /// an external command's diagnostics never carry the shell's
    /// `script: line N:` envelope (rubash#1596; the same convention
    /// rubash#1309 established for cat's operand errors).
    fn report_cat_closed_stdin(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        // Same argv[0] rule as external_cat (rubash#3315).
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        let mut stderr = Vec::new();
        writeln!(&mut stderr, "{prog}: -: Bad file descriptor")?;
        writeln!(
            &mut stderr,
            "{prog}: closing standard input: Bad file descriptor"
        )?;
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(())
    }

    /// The `-' operand's bytes: the command's own stdin source (heredoc /
    /// captured stdin / fd 0 endpoint), drained once. Best-effort for the
    /// common shapes — a live inherited pipe is read to EOF.
    fn cat_stdin_operand_bytes(&mut self, cmd: &CommandNode) -> Vec<u8> {
        use std::io::Read;
        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
            return crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input);
        }
        // rubash#3792: the `-' operand's stdin is a `<&N` dup of a
        // write-only fd — the text channel declined above (the dup
        // serves no bytes; its reads fail EBADF), and fd 0 was never
        // rebound, so the fall-throughs below would hand back an
        // empty stream and exit 0. Record the hard read error the
        // #2101 face already reports for the `-' operand
        // (`{prog}: -: ...`, status 1); the caller takes it from
        // fd_table.read_error.
        if self.cat_stdin_write_only_dup_source(cmd).is_some() {
            self.fd_table.read_error = Some("Bad file descriptor".to_string());
            return Vec::new();
        }
        if !matches!(
            self.fd_table.read_endpoint(0),
            None | Some(FdReadEndpoint::InheritedProcessStdin)
        ) {
            if let Some(bytes) = self.fd_table.read_all_bytes(0) {
                return bytes;
            }
        }
        if cmd.redirect_in.is_none() && cmd.heredoc.is_none() && cmd.here_string.is_none() {
            // rubash#4149: a live console stdin is collected through
            // the canonical line discipline, like the streaming arms.
            if self.console_line_discipline_armed() {
                return self.disciplined_process_stdin_bytes().unwrap_or_default();
            }
            let mut stdin = std::io::stdin().lock();
            let mut bytes = Vec::new();
            let _ = stdin.read_to_end(&mut bytes);
            return bytes;
        }
        Vec::new()
    }

    /// True when the command's stdin is the real process stdin — the only
    /// `cat -' source whose buffered drain can block on a live cross-process
    /// writer (coproc pipes). Mirrors the last-resort arm of
    /// cat_stdin_operand_bytes.
    fn cat_stdin_is_real_process_stdin(&self, cmd: &CommandNode) -> bool {
        if cmd.redirect_in.is_some() || cmd.heredoc.is_some() || cmd.here_string.is_some() {
            return false;
        }
        // rubash#3995: classify from non-consuming facts only. The
        // earlier probe called stdin_string_for_command, whose
        // fd-table arm DRAINS a File endpoint's shared-offset stream
        // (read_fd_read_endpoint_bytes read_to_end): for a `cat -`
        // inside a compound whose redirect bound fd 0 in the table,
        // or after an exec rebind (the cat node itself carries no
        // redirect), the probe ate the bytes and the operand serve
        // in cat_stdin_operand_bytes then read an exhausted stream
        // -- the grouped `cat -` printed nothing. Every Some-arm of
        // that text ladder has a presence-level twin: an fd-0
        // redirect winner on the command (heredoc / here-string /
        // dup / file / close), a closed fd 0, a staged FUNCTION_STDIN
        // buffer, or an in-memory fd-0 endpoint (the Text /
        // ProcessSubstitution snapshot). What remains is settled by
        // the endpoint-class check below, exactly as before.
        if super::shell_options::fd0_stdin_redirect_winner(cmd).is_some() {
            return false;
        }
        if self.fd_table.is_closed(0) {
            return false;
        }
        if self.function_stdin_remaining().is_some() {
            return false;
        }
        if self.fd_table.input_snapshot_bytes(0).is_some() {
            return false;
        }
        matches!(
            self.fd_table.read_endpoint(0),
            None | Some(FdReadEndpoint::InheritedProcessStdin)
        )
    }

    /// The `-' operand's streaming copy: read a chunk, emit it, repeat —
    /// GNU cat.c's byte-copy loop. Identity options only (formatting needs
    /// whole-stream state).
    fn stream_cat_stdin_operand(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        use std::io::Read;
        // The output target is opened ONCE for the whole copy: `write_cat_output`
        // recreates (truncates) it per call, so a per-8 KiB-chunk caller kept
        // only the last chunk (niubash#198).
        let mut sink = self.open_cat_output_sink(cmd)?;
        // rubash#4149: a live console stdin streams through the
        // canonical line discipline; every other source keeps the
        // raw chunk copy below.
        if self.console_line_discipline_armed() {
            return self.stream_disciplined_cat_stdin(cmd, &mut sink);
        }
        let mut stdin = std::io::stdin().lock();
        let mut buffer = [0_u8; 8192];
        let mut wrote_any = false;
        loop {
            let count = stdin.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            wrote_any = true;
            match sink.as_mut() {
                Some(file) => crate::fd::write_redirect_file_all(file, &buffer[..count])?,
                None => self.write_cat_output(cmd, &buffer[..count])?,
            }
        }
        if !wrote_any && sink.is_none() {
            self.write_cat_output(cmd, &[])?;
        }
        Ok(())
    }
    /// rubash#1952: stream a live fd-table File endpoint (a process
    /// substitution's pipe read end) to the cat output as bytes
    /// arrive, the way GNU cat.c copies the dup'd descriptor — the
    /// buffered operand serve drains the endpoint whole and starves
    /// on a non-terminating producer. The output target is opened
    /// ONCE for the whole copy (see stream_cat_stdin_operand).
    fn stream_cat_file_operand(
        &mut self,
        cmd: &CommandNode,
        file: &FileFd,
        sink: &mut Option<crate::fd::RedirectFile>,
    ) -> Result<(), ExecuteError> {
        loop {
            let chunk = crate::fd::read_some(file.handle, 8192).map_err(ExecuteError::IoError)?;
            if chunk.is_empty() {
                break;
            }
            match sink.as_mut() {
                Some(sink_file) => crate::fd::write_redirect_file_all(sink_file, &chunk)?,
                None => self.write_cat_output(cmd, &chunk)?,
            }
        }
        Ok(())
    }

    /// rubash#4149: whether the inherited process stdin is a Windows
    /// console in line-input mode — the one stdin source whose bytes
    /// need the canonical line discipline (read_helpers::
    /// ConsoleLineDiscipline). Pipes, files and Unix ttys already
    /// deliver the GNU stream (a Unix kernel applies the discipline
    /// itself), so their readers keep the raw copies below. The one
    /// armed gate for every inherited-stdin consumer — the streaming
    /// and buffered cat readers here, and the drain-style text
    /// consumer (read_inherited_process_stdin_to_string, rubash#4172).
    pub(in crate::executor) fn console_line_discipline_armed(&self) -> bool {
        cfg!(windows)
            && super::read_helpers::stdin_veof_armed(crate::fd::process_std_handle(0), false)
    }

    /// rubash#4149: collect the inherited process stdin through the
    /// canonical line discipline (console source only; see
    /// console_line_discipline_armed). Byte-wise reads like the read
    /// transports (read_helpers::read_stdin_until), so an EOF verdict
    /// stops the collection with the rest of the stream still queued
    /// for the next reader.
    pub(in crate::executor) fn disciplined_process_stdin_bytes(&self) -> std::io::Result<Vec<u8>> {
        let handle = crate::fd::process_std_handle(0);
        let mut discipline = super::read_helpers::ConsoleLineDiscipline::new();
        let mut out = Vec::new();
        loop {
            let buf = crate::fd::read_some(handle, 1)?;
            if buf.is_empty() {
                discipline.finish(&mut out);
                break;
            }
            if discipline.feed(buf[0], &mut out) {
                break;
            }
        }
        Ok(out)
    }

    /// rubash#4149: stream the inherited process stdin through the
    /// canonical line discipline into the cat output sink (console
    /// source only), emitting each line/flush as it becomes
    /// deliverable — GNU cat.c's byte-copy loop under a canonical
    /// tty, where a VEOF flush reaches the child before any newline.
    fn stream_disciplined_cat_stdin(
        &mut self,
        cmd: &CommandNode,
        sink: &mut Option<crate::fd::RedirectFile>,
    ) -> Result<(), ExecuteError> {
        let handle = crate::fd::process_std_handle(0);
        let mut discipline = super::read_helpers::ConsoleLineDiscipline::new();
        let mut out: Vec<u8> = Vec::new();
        loop {
            let buf = crate::fd::read_some(handle, 1).map_err(ExecuteError::IoError)?;
            let verdict = if buf.is_empty() {
                discipline.finish(&mut out);
                true
            } else {
                discipline.feed(buf[0], &mut out)
            };
            if !out.is_empty() {
                let chunk = std::mem::take(&mut out);
                match sink.as_mut() {
                    Some(file) => crate::fd::write_redirect_file_all(file, &chunk)?,
                    None => self.write_cat_output(cmd, &chunk)?,
                }
            }
            if verdict {
                break;
            }
        }
        Ok(())
    }

    fn stream_inherited_cat(
        &mut self,
        cmd: &CommandNode,
        options: &CatOptions,
    ) -> Result<bool, ExecuteError> {
        use std::io::Read;

        if !options.identity() {
            // The line filters (numbering, squeeze, $-ends) carry state
            // across the whole stream, so a formatting invocation reads to
            // EOF first (GNU streams; the in-process emulation buffers —
            // bounded by the input, like every other emulated reader).
            // rubash#4149: a live console stdin is collected through
            // the canonical line discipline instead of raw.
            if self.console_line_discipline_armed() {
                let input = self.disciplined_process_stdin_bytes()?;
                self.write_cat_output(cmd, &cat_format(&input, options))?;
                self.exit_code = 0;
                return Ok(true);
            }
            let mut stdin = std::io::stdin().lock();
            let mut input = Vec::new();
            stdin.read_to_end(&mut input)?;
            self.write_cat_output(cmd, &cat_format(&input, options))?;
            self.exit_code = 0;
            return Ok(true);
        }
        let mut sink = self.open_cat_output_sink(cmd)?;
        // rubash#4149: a live console stdin streams through the
        // canonical line discipline; every other source keeps the
        // raw chunk copy below.
        if self.console_line_discipline_armed() {
            self.stream_disciplined_cat_stdin(cmd, &mut sink)?;
            self.exit_code = 0;
            return Ok(true);
        }
        let mut stdin = std::io::stdin().lock();
        let mut buffer = [0_u8; 8192];
        let mut wrote_any = false;
        loop {
            let count = stdin.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            wrote_any = true;
            match sink.as_mut() {
                Some(file) => crate::fd::write_redirect_file_all(file, &buffer[..count])?,
                None => self.write_cat_output(cmd, &buffer[..count])?,
            }
        }
        if !wrote_any && sink.is_none() {
            self.write_cat_output(cmd, &[])?;
        }
        self.exit_code = 0;
        Ok(true)
    }

    fn external_sed(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1903 residual census (S6, 2026-10-29): this arm can
        // never read a file operand — sed_script_args declines any
        // invocation carrying one — so there is no emulated-reader
        // face that could mistake a WinuxCmd fifo marker for a plain
        // file; operand shapes fall through to the spawned sed,
        // whose own side bridges the rendezvous. The pipeline sed
        // arm shares the same admission, and the only grep arm
        // (pipeline_exec::inline_grep_args) declines file operands
        // identically. cat, the one emulated reader that does take
        // operands, is bridged above (path_is_winuxcmd_fifo).
        //
        // cmd.words are the already-expanded argv (the simple-command
        // executor expanded each word once, execute_cmd.c
        // execute_disk_command -> expand_words). Re-running expand_word here
        // would be a second expansion pass: a quoted argument whose literal
        // text contains ` or $ (e.g. sed 's/\`x\`/y/' — single-quoted data,
        // parse.y:5416 read_token_word shellquote branch) gets its decoded
        // backticks re-scanned as live command substitution and executed
        // (rubash#177). Use the argv as-is.
        let args = cmd.words[1..].to_vec();
        if apply_simple_sed_args("", &args).is_none() {
            return Ok(false);
        }
        let Some(input) = self
            .stdin_string_for_command_mut(cmd)
            .or_else(|| self.read_function_stdin('\0', None, false, false, false))
            .or_else(|| self.read_inherited_process_stdin_to_string())
        else {
            return Ok(false);
        };
        let Some(output) = apply_simple_sed_args(&input, &args) else {
            return Ok(false);
        };
        self.write_cat_output(cmd, output.as_bytes())?;
        self.exit_code = 0;
        Ok(true)
    }

    fn external_mkfifo(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1725 (2026-10-27 narrowing ruling): off Windows the
        // platform has a real fifo object, so the emulation must not
        // answer at all — decline and let the resolved PATH binary
        // create the fifo (dispatch reaches this handler only when the
        // name resolved, rubash#1545).
        //
        // rubash#1903 supersedes the Windows half of the #1725
        // refusal. That refusal's rationale was that creating a
        // regular file instead of a fifo "would silently change
        // semantics (a fifo's blocking open/read behavior would
        // become an instant regular-file EOF)". The premise is gone:
        // the shell now recognizes the WinuxCmd fifo marker and
        // bridges redirect opens of it to the named-pipe rendezvous
        // (crate::winuxcmd_fifo), so creating the marker in WinuxCmd's
        // on-disk format completes the semantics instead of faking
        // them — `mkfifo f; echo hi > f & cat f` works end to end,
        // and WinuxCmd tools bridge the same marker from their side.
        // GNU coreutils mkfifo reports per-operand failures and
        // exits 1 — the creation loop below keeps that shape.
        #[cfg(not(windows))]
        {
            let _ = cmd;
            Ok(false)
        }
        #[cfg(windows)]
        {
            // -m/--mode consumes a value; -Z/--context is accepted
            // and ignored (no SELinux context exists on Windows).
            // argv as-is — no second expand_word pass (issue
            // #555, see external_mkdir). Diagnostics are the emulated
            // command's own stderr and go through the command's
            // redirections (rubash#1372/#1725), never straight to the
            // terminal via the shell's default stderr.
            //
            // rubash#1945: the usage-error shapes are GNU's, not the
            // per-operand refusal — a missing -m value and a missing
            // operand are getopt/operand diagnostics with the Try
            // line, and an invocation with no operand at all must
            // not exit 0 in silence.
            let mut mode_pending: Option<bool> = None; // Some(true): --mode form
            let mut mode: Option<String> = None;
            let mut no_more_flags = false;
            let mut failed = false;
            let mut operands: Vec<&str> = Vec::new();
            let mut stderr: Vec<u8> = Vec::new();
            'words: for word in &cmd.words[1..] {
                let expanded = word.as_str();
                if mode_pending.is_some() {
                    mode = Some(expanded.to_string());
                    mode_pending = None;
                    continue;
                }
                if !no_more_flags && expanded == "--" {
                    no_more_flags = true;
                    continue;
                }
                if !no_more_flags && expanded.starts_with("--") {
                    let (typed, attached) = match expanded[2..].split_once('=') {
                        Some((name, value)) => (name, Some(value)),
                        None => (&expanded[2..], None),
                    };
                    match resolve_long_option(typed, MKFIFO_LONG_OPTIONS) {
                        LongResolution::Matched(entry) => {
                            if entry.arg == LongArg::NoArg && attached.is_some() {
                                diag_option_no_argument_allowed(&mut stderr, "mkfifo", entry.name);
                                failed = true;
                                break 'words;
                            }
                            if entry.name == "mode" {
                                match attached {
                                    Some(value) => mode = Some(value.to_string()),
                                    None => mode_pending = Some(true),
                                }
                            }
                        }
                        LongResolution::Unknown => {
                            diag_unrecognized_option(&mut stderr, "mkfifo", expanded);
                            failed = true;
                            break 'words;
                        }
                        LongResolution::Ambiguous(candidates) => {
                            diag_ambiguous_option(&mut stderr, "mkfifo", expanded, &candidates);
                            failed = true;
                            break 'words;
                        }
                        // No mkfifo table entry is no_abbrev.
                        LongResolution::Abbreviated(_) => {}
                    }
                    continue;
                }
                if !no_more_flags && expanded.starts_with('-') && expanded != "-" {
                    let cluster: Vec<char> = expanded[1..].chars().collect();
                    let mut position = 0;
                    while position < cluster.len() {
                        match cluster[position] {
                            // -m takes the rest of the cluster as
                            // its value, or the next word when it
                            // ends the cluster.
                            'm' => {
                                if position + 1 == cluster.len() {
                                    mode_pending = Some(false);
                                } else {
                                    mode = Some(cluster[position + 1..].iter().collect());
                                }
                                break;
                            }
                            'Z' => {}
                            bad => {
                                diag_invalid_short_option(&mut stderr, "mkfifo", bad);
                                failed = true;
                                break 'words;
                            }
                        }
                        position += 1;
                    }
                    continue;
                }
                operands.push(expanded);
            }
            if !failed {
                if let Some(long_form) = mode_pending {
                    if long_form {
                        diag_option_requires_argument(&mut stderr, "mkfifo", "mode");
                    } else {
                        diag_short_option_requires_argument(&mut stderr, "mkfifo", 'm');
                    }
                    failed = true;
                } else if operands.is_empty() {
                    let _ = writeln!(stderr, "mkfifo: missing operand");
                    diag_try_line(&mut stderr, "mkfifo");
                    failed = true;
                } else if let Some(mode) = &mode {
                    if mode.is_empty() || !mode.chars().all(|ch| ('0'..='7').contains(&ch)) {
                        let _ = writeln!(stderr, "mkfifo: invalid mode '{mode}'");
                        failed = true;
                    }
                }
            }
            if !failed {
                // WinuxCmd's readonly rule (mkfifo.cpp): an octal
                // mode without any write bit — no digit from 02367
                // anywhere — maps to the DOS readonly attribute.
                let readonly = mode.as_deref().is_some_and(|mode| {
                    !mode.is_empty()
                        && mode.chars().all(|ch| ('0'..='7').contains(&ch))
                        && !mode.contains(['0', '2', '3', '6', '7'])
                });
                for expanded in &operands {
                    let path = self
                        .session_path(shell_path_to_windows(expanded, &self.shell_state.env_vars));
                    // GNU coreutils reports per-operand failures and
                    // continues with the rest, exiting 1.
                    if std::fs::metadata(&path).is_ok() {
                        let _ = writeln!(
                            stderr,
                            "mkfifo: cannot create fifo '{expanded}': File exists"
                        );
                        failed = true;
                        continue;
                    }
                    if let Err(error) = crate::winuxcmd_fifo::create_winuxcmd_fifo(&path, readonly)
                    {
                        let _ = writeln!(
                            stderr,
                            "mkfifo: cannot create fifo '{expanded}': {}",
                            crate::posix_errors::message(&error)
                        );
                        failed = true;
                    }
                }
            }
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = if failed { 1 } else { 0 };
            Ok(true)
        }
    }
}

/// gnulib getopt_long resolution shared by the emulated coreutils
/// applets in this file (cp/touch/rm/mkfifo): a typed long option
/// resolves by exact match or by unambiguous prefix against the
/// command's table, and option VALUES resolve the same way through
/// argmatch. The diagnostic forms are the coreutils 9.4 shapes
/// measured against the local oracle (rubash#1941/#1942/#1946/#1947):
/// an unknown option is reported with the whole typed word (an
/// attached `=value` included), an ambiguous prefix lists every
/// candidate in table order (again with the whole typed word), a
/// no-argument option given `=value` and a value-list failure are
/// reported under the canonical name, and every form carries the
/// `Try '<cmd> --help'` line except rm's preserve-root pair, which
/// coreutils prints bare.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LongArg {
    /// No argument; an attached `=value` is an error.
    NoArg,
    /// An argument is required: attached, or the next word.
    Required,
    /// An argument may be attached with `=` but the next word is
    /// never consumed.
    Optional,
}

#[derive(Clone, Copy)]
struct LongOption {
    name: &'static str,
    arg: LongArg,
    /// rm's --no-preserve-root: coreutils accepts the option only
    /// spelled in full (`rm: you may not abbreviate the
    /// --no-preserve-root option`, no Try line).
    no_abbrev: bool,
}

const fn long_option(name: &'static str, arg: LongArg) -> LongOption {
    LongOption {
        name,
        arg,
        no_abbrev: false,
    }
}

const fn long_option_no_abbrev(name: &'static str, arg: LongArg) -> LongOption {
    LongOption {
        name,
        arg,
        no_abbrev: true,
    }
}

enum LongResolution<'a> {
    Matched(&'a LongOption),
    Unknown,
    Ambiguous(Vec<&'a str>),
    /// The typed text abbreviates a no_abbrev option.
    Abbreviated(&'a LongOption),
}

/// Resolve the name part of one `--name[=value]` word against TABLE
/// the way gnulib getopt_long does: an exact match wins outright;
/// otherwise the typed text must be a prefix of exactly one entry.
fn resolve_long_option<'a>(typed: &str, table: &'a [LongOption]) -> LongResolution<'a> {
    if typed.is_empty() {
        return LongResolution::Unknown;
    }
    if let Some(entry) = table.iter().find(|entry| entry.name == typed) {
        return LongResolution::Matched(entry);
    }
    let matches: Vec<&LongOption> = table
        .iter()
        .filter(|entry| entry.name.starts_with(typed))
        .collect();
    match matches.as_slice() {
        [] => LongResolution::Unknown,
        [only] => {
            if only.no_abbrev {
                LongResolution::Abbreviated(only)
            } else {
                LongResolution::Matched(only)
            }
        }
        many => LongResolution::Ambiguous(many.iter().map(|entry| entry.name).collect()),
    }
}

/// coreutils argmatch for an option VALUE (cp --preserve lists,
/// touch --time, cp --update): the value resolves by exact match or
/// unambiguous prefix; entries sharing a group collapse into one
/// value (touch's --time synonyms atime/access/use are one value, so
/// `ac` is unambiguous). The empty value matches every entry and is
/// therefore ambiguous whenever the list names two values — the
/// "ambiguous argument ''" wording, never "invalid".
enum ArgMatch<'a> {
    Matched(&'a str, u8),
    Invalid,
    Ambiguous,
}

fn argmatch<'a>(value: &str, valid: &[(&'a str, u8)]) -> ArgMatch<'a> {
    if let Some((name, group)) = valid.iter().find(|(name, _)| *name == value) {
        return ArgMatch::Matched(name, *group);
    }
    let mut matched: Option<(&str, u8)> = None;
    for (name, group) in valid {
        if !name.starts_with(value) {
            continue;
        }
        match matched {
            None => matched = Some((name, *group)),
            Some((_, seen_group)) if seen_group == *group => {}
            Some(_) => return ArgMatch::Ambiguous,
        }
    }
    match matched {
        Some((name, group)) => ArgMatch::Matched(name, group),
        None => ArgMatch::Invalid,
    }
}

fn diag_try_line(stderr: &mut Vec<u8>, prog: &str) {
    let _ = writeln!(stderr, "Try '{prog} --help' for more information.");
}

/// `<prog>: unrecognized option '--<whole typed word>'` + Try line.
/// The whole word is reported, an attached `=value` included
/// (glibc getopt_long; measured for cp/rm/touch alike).
fn diag_unrecognized_option(stderr: &mut Vec<u8>, prog: &str, whole_word: &str) {
    let _ = writeln!(stderr, "{prog}: unrecognized option '{whole_word}'");
    diag_try_line(stderr, prog);
}

/// `<prog>: option '--<whole typed word>' is ambiguous; possibilities:
/// '--a' '--b'` + Try line, candidates in table order.
fn diag_ambiguous_option(stderr: &mut Vec<u8>, prog: &str, whole_word: &str, candidates: &[&str]) {
    let listed: Vec<String> = candidates
        .iter()
        .map(|name| format!("'--{name}'"))
        .collect();
    let _ = writeln!(
        stderr,
        "{prog}: option '{whole_word}' is ambiguous; possibilities: {}",
        listed.join(" ")
    );
    diag_try_line(stderr, prog);
}

/// `<prog>: option '--<canonical>' doesn't allow an argument` + Try
/// line (rubash#1946: the canonical name is reported even when the
/// user typed an abbreviation).
fn diag_option_no_argument_allowed(stderr: &mut Vec<u8>, prog: &str, canonical: &str) {
    let _ = writeln!(
        stderr,
        "{prog}: option '--{canonical}' doesn't allow an argument"
    );
    diag_try_line(stderr, prog);
}

/// `<prog>: option '--<canonical>' requires an argument` + Try line.
fn diag_option_requires_argument(stderr: &mut Vec<u8>, prog: &str, canonical: &str) {
    let _ = writeln!(
        stderr,
        "{prog}: option '--{canonical}' requires an argument"
    );
    diag_try_line(stderr, prog);
}

/// `<prog>: option requires an argument -- '<ch>'` + Try line (the
/// short-option missing-value form).
fn diag_short_option_requires_argument(stderr: &mut Vec<u8>, prog: &str, flag: char) {
    let _ = writeln!(stderr, "{prog}: option requires an argument -- '{flag}'");
    diag_try_line(stderr, prog);
}

/// `<prog>: invalid option -- '<ch>'` + Try line.
fn diag_invalid_short_option(stderr: &mut Vec<u8>, prog: &str, flag: char) {
    let _ = writeln!(stderr, "{prog}: invalid option -- '{flag}'");
    diag_try_line(stderr, prog);
}

/// `<prog>: invalid argument '<value>' for '--<canonical>'` (or the
/// "ambiguous argument" wording) + the `Valid arguments are:` block
/// (one `  - '<line>'` per line) + Try line — the argmatch failure
/// form shared by cp --preserve/--update and touch --time.
fn diag_invalid_value(
    stderr: &mut Vec<u8>,
    prog: &str,
    canonical: &str,
    value: &str,
    ambiguous: bool,
    valid_lines: &[&str],
) {
    if ambiguous {
        let _ = writeln!(
            stderr,
            "{prog}: ambiguous argument '{value}' for '--{canonical}'"
        );
    } else {
        let _ = writeln!(
            stderr,
            "{prog}: invalid argument '{value}' for '--{canonical}'"
        );
    }
    let _ = writeln!(stderr, "Valid arguments are:");
    for line in valid_lines {
        let _ = writeln!(stderr, "  - '{line}'");
    }
    diag_try_line(stderr, prog);
}

/// mkfifo's long-option table (coreutils mkfifo.c).
#[cfg_attr(not(windows), allow(dead_code))]
const MKFIFO_LONG_OPTIONS: &[LongOption] = &[
    long_option("context", LongArg::Optional),
    long_option("help", LongArg::NoArg),
    long_option("mode", LongArg::Required),
    long_option("version", LongArg::NoArg),
];

/// rm's long-option table (coreutils rm.c). --no-preserve-root is
/// no_abbrev: coreutils accepts it only spelled in full.
const RM_LONG_OPTIONS: &[LongOption] = &[
    long_option("dir", LongArg::NoArg),
    long_option("force", LongArg::NoArg),
    long_option("help", LongArg::NoArg),
    long_option("interactive", LongArg::Optional),
    long_option("one-file-system", LongArg::NoArg),
    long_option_no_abbrev("no-preserve-root", LongArg::NoArg),
    long_option("preserve-root", LongArg::Optional),
    long_option("recursive", LongArg::NoArg),
    long_option("verbose", LongArg::NoArg),
    long_option("version", LongArg::NoArg),
];

/// rubash#1636: whether an rm invocation carries an option shape
/// the emulation accepts but does not implement — the interactive
/// forms (-i/-I/--interactive, any `--interactive=WHEN`) and
/// --one-file-system. The scan mirrors the handler's classification:
/// options may appear anywhere before the `--` terminator (getopt
/// permutation); words after it are operands, as is a bare `-`.
fn rm_declines(words: &[String]) -> bool {
    let mut no_more_options = false;
    for word in words {
        let arg = word.as_str();
        if no_more_options {
            continue;
        }
        if arg == "--" {
            no_more_options = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let typed = long.split('=').next().unwrap_or(long);
            if let LongResolution::Matched(entry) = resolve_long_option(typed, RM_LONG_OPTIONS) {
                if matches!(entry.name, "interactive" | "one-file-system") {
                    return true;
                }
            }
            continue;
        }
        if arg.len() > 1
            && arg.starts_with('-')
            && arg[1..].chars().any(|ch| ch == 'i' || ch == 'I')
        {
            return true;
        }
    }
    false
}

/// rubash#1636: whether a mkdir invocation uses any option shape
/// other than the two the emulation implements exactly (-p and
/// --parents). The handler's parse consumes every other `-`-word as
/// a flag and drops it, so the declined class is "any option word in
/// flag position" (before the `--` terminator): -m/--mode in every
/// form, -v/--verbose, -Z/--context, bundles carrying them, unknown
/// options, and the --help/--version info requests.
/// rubash#4150: a prefix that is exactly a drive designator —
/// `C:` or `/C:` — while the operand continues past it with '/'
/// names the drive root, not a relative directory: the operand
/// is drive-absolute, and GNU coreutils mkdir.c `make_ancestors`
/// never creates the root. Returns the drive letter. A bare
/// `C:` OPERAND (nothing follows it) is not a root spelling —
/// it keeps the funnel's relative colon-name encoding, the
/// Git Bash agreement of the report's example 3.
fn mkdir_drive_root_prefix(operand: &str, prefix: &str) -> Option<char> {
    let letter = match prefix.as_bytes() {
        [letter, b':'] if letter.is_ascii_alphabetic() => *letter as char,
        [b'/', letter, b':'] if letter.is_ascii_alphabetic() => *letter as char,
        _ => return None,
    };
    if operand.as_bytes().get(prefix.len()) == Some(&b'/') {
        Some(letter)
    } else {
        None
    }
}

/// rubash#4150: whether the operand carries a colon in a
/// non-final component (`x:y/z`, `C:/a:b/c`). The funnel
/// encodes a colon only in the final component, so for these
/// operands resolving each ancestor prefix independently is
/// not chain-preserving — the walk resolves them as a chain
/// instead (see mkdir_create_parents). A leading drive
/// designator (`C:` of a drive-absolute operand) is a root
/// spelling, not a name colon, and does not count.
fn mkdir_colon_component_chains(operand: &str) -> bool {
    let components: Vec<&str> = operand.split('/').filter(|c| !c.is_empty()).collect();
    if components.len() < 2 {
        return false;
    }
    let mut first = 0;
    let head = components[0];
    if head.len() == 2 && head.as_bytes()[0].is_ascii_alphabetic() && head.as_bytes()[1] == b':' {
        // The designator counts only when the operand continues
        // with '/' right after it (drive-absolute); `C:foo/z`
        // keeps `C:foo` as an ordinary colon component.
        let after = if operand.starts_with('/') { 3 } else { 2 };
        if operand.as_bytes().get(after) == Some(&b'/') {
            first = 1;
        }
    }
    components[first..components.len() - 1]
        .iter()
        .any(|component| component.contains(':'))
}

/// The operand text truncated after each of its components, in
/// order: `a/b` -> ["a", "a/b"], `./a/b` -> [".", "./a",
/// "./a/b"], `a/./b` -> ["a", "a/.", "a/./b"], `a//b` ->
/// ["a", "a//b"]. The literal separators survive — GNU names the
/// failing component in the operand's own spelling (rubash#3333).
/// An operand of only slashes, or the empty string, yields no
/// prefix. Slicing is safe: cuts land on '/' bytes, which are
/// ASCII and never inside a multi-byte UTF-8 sequence.
fn mkdir_parent_prefixes(operand: &str) -> Vec<&str> {
    let bytes = operand.as_bytes();
    let mut prefixes = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i] == b'/' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j] != b'/' {
            j += 1;
        }
        prefixes.push(&operand[..j]);
        i = j;
    }
    prefixes
}

fn mkdir_declines(words: &[String]) -> bool {
    let mut no_more_flags = false;
    for word in words {
        let arg = word.as_str();
        if no_more_flags {
            continue;
        }
        if arg == "--" {
            no_more_flags = true;
            continue;
        }
        if arg.len() > 1 && arg.starts_with('-') && arg != "-p" && arg != "--parents" {
            return true;
        }
    }
    false
}

/// touch's long-option table (coreutils touch.c). --file is NOT in
/// it: coreutils 9.4 answers `unrecognized option '--file'`.
const TOUCH_LONG_OPTIONS: &[LongOption] = &[
    long_option("date", LongArg::Required),
    long_option("help", LongArg::NoArg),
    long_option("no-create", LongArg::NoArg),
    long_option("no-dereference", LongArg::NoArg),
    long_option("reference", LongArg::Required),
    long_option("time", LongArg::Required),
    long_option("version", LongArg::NoArg),
];

/// touch --time values with their argmatch groups: the three atime
/// synonyms are one value, the two mtime synonyms another, so a
/// prefix naming only synonyms of one value is unambiguous.
const TOUCH_TIME_VALUES: &[(&str, u8)] = &[
    ("atime", 0),
    ("access", 0),
    ("use", 0),
    ("mtime", 1),
    ("modify", 1),
];

/// The --time `Valid arguments are:` lines, in the shape
/// diag_invalid_value prints them (`  - '<line>'` per line).
const TOUCH_TIME_VALID_LINES: &[&str] = &["atime', 'access', 'use", "mtime', 'modify"];

/// rubash#1636: whether a touch invocation declines — it carries
/// -h/--no-dereference (parsed as a no-op; the stamp would land on
/// the symlink target instead of the link), or it has no operands at
/// all (the emulation exited 0 silently; GNU reports a missing file
/// operand). The walk mirrors the handler's option grammar so value
/// words for -t/-d/-r/--date/--reference/--time are never mistaken
/// for operands or options.
fn touch_declines(words: &[String]) -> bool {
    let mut operands = 0usize;
    let mut no_more_options = false;
    let mut index = 0;
    while index < words.len() {
        let arg = words[index].as_str();
        index += 1;
        if no_more_options || !arg.starts_with('-') || arg == "-" {
            operands += 1;
            continue;
        }
        if arg == "--" {
            no_more_options = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (typed, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            if let LongResolution::Matched(entry) = resolve_long_option(typed, TOUCH_LONG_OPTIONS) {
                match entry.name {
                    "no-dereference" => return true,
                    "date" | "reference" | "time" if attached.is_none() => {
                        index += 1;
                    }
                    _ => {}
                }
            }
            continue;
        }
        let shorts = &arg[1..];
        let mut position = 0;
        let mut cluster_done = false;
        while position < shorts.len() && !cluster_done {
            let flag = shorts[position..].chars().next().unwrap_or('\0');
            position += flag.len_utf8();
            match flag {
                'h' => return true,
                't' | 'd' | 'r' => {
                    if position >= shorts.len() {
                        index += 1;
                    }
                    cluster_done = true;
                }
                _ => {}
            }
        }
    }
    operands == 0
}

/// cp's long-option table in coreutils cp.c declaration order —
/// the order is observable: an ambiguous prefix lists its candidates
/// in table order (measured: `--re` → '--recursive'
/// '--remove-destination' '--reflink'; `--c` → '--copy-contents'
/// '--context').
const CP_LONG_OPTIONS: &[LongOption] = &[
    long_option("archive", LongArg::NoArg),
    long_option("attributes-only", LongArg::NoArg),
    long_option("backup", LongArg::Optional),
    long_option("copy-contents", LongArg::NoArg),
    long_option("context", LongArg::Optional),
    long_option("dereference", LongArg::NoArg),
    long_option("force", LongArg::NoArg),
    long_option("help", LongArg::NoArg),
    long_option("interactive", LongArg::NoArg),
    long_option("link", LongArg::NoArg),
    long_option("logical", LongArg::NoArg),
    long_option("no-clobber", LongArg::NoArg),
    long_option("no-dereference", LongArg::NoArg),
    long_option("no-preserve", LongArg::Required),
    long_option("no-target-directory", LongArg::NoArg),
    long_option("one-file-system", LongArg::NoArg),
    long_option("parents", LongArg::NoArg),
    long_option("physical", LongArg::NoArg),
    long_option("preserve", LongArg::Optional),
    long_option("recursive", LongArg::NoArg),
    long_option("remove-destination", LongArg::NoArg),
    long_option("reflink", LongArg::Optional),
    long_option("sparse", LongArg::Required),
    long_option("strip-trailing-slashes", LongArg::NoArg),
    long_option("suffix", LongArg::Required),
    long_option("symbolic-link", LongArg::NoArg),
    long_option("target-directory", LongArg::Required),
    long_option("update", LongArg::Optional),
    long_option("verbose", LongArg::NoArg),
    long_option("version", LongArg::NoArg),
];

/// The cp long options whose semantics this emulation does not
/// implement: resolving to one declines the invocation to the real
/// binary (the cp_declines narrowing, rubash#1636). --dereference
/// and --logical are NOT here: the emulation always follows links,
/// so both are honest no-ops.
fn cp_long_option_declines(name: &str) -> bool {
    matches!(
        name,
        "attributes-only"
            | "backup"
            | "copy-contents"
            | "context"
            | "force"
            | "help"
            | "link"
            | "no-dereference"
            | "no-target-directory"
            | "one-file-system"
            | "parents"
            | "physical"
            | "reflink"
            | "sparse"
            | "strip-trailing-slashes"
            | "suffix"
            | "symbolic-link"
            | "version"
    )
}

/// The --preserve/--no-preserve attribute names (coreutils cp.c
/// argmatch table), in the order the `Valid arguments are:` block
/// prints them.
const CP_PRESERVE_VALUES: &[(&str, u8)] = &[
    ("mode", 0),
    ("timestamps", 1),
    ("ownership", 2),
    ("links", 3),
    ("context", 4),
    ("xattr", 5),
    ("all", 6),
];

const CP_PRESERVE_VALID_LINES: &[&str] = &[
    "mode",
    "timestamps",
    "ownership",
    "links",
    "context",
    "xattr",
    "all",
];

/// The --update values (coreutils cp.c argmatch table).
const CP_UPDATE_VALUES: &[(&str, u8)] = &[("all", 0), ("none", 1), ("older", 2)];

const CP_UPDATE_VALID_LINES: &[&str] = &["all", "none", "older"];

/// The attributes a cp invocation preserves (rubash#1941): mode and
/// timestamps are stamped by cp_apply_preserved; links reroutes a
/// repeated source inode to a hard link (cp_link_destination); xattr
/// and context copy through the platform attribute store on unix.
/// Ownership parses and is skipped, matching what an unprivileged
/// GNU cp can actually honor.
#[derive(Clone, Copy, Default)]
struct CpPreserve {
    mode: bool,
    times: bool,
    links: bool,
    xattr: bool,
    context: bool,
}

impl CpPreserve {
    fn set_all(&mut self, value: bool) {
        self.mode = value;
        self.times = value;
        self.links = value;
        self.xattr = value;
        self.context = value;
    }
}

/// One bad --preserve/--no-preserve element: the offending text and
/// whether argmatch found it ambiguous (an empty element, or a
/// prefix of two attributes) rather than invalid.
struct CpBadAttribute {
    text: String,
    ambiguous: bool,
}

/// rubash#1636: whether a cp invocation uses an option shape the
/// emulation accepts but does not implement — link creation
/// (-l/--link, -s/--symbolic-link: both produced a plain copy), the
/// no-dereference policy (-d/-P/--no-dereference: the copy always
/// follows symlinks), --parents, the backup machinery (--backup,
/// -S/--suffix), -Z/--context, -f/--force (the unlink-and-retry
/// semantics are not modeled), the --help/--version info requests
/// (--help printed the emulation's own short text to stderr), and
/// --update values other than the implemented `older` semantics
/// (any value, `all` included, was read as `older`; a bare --update
/// is `older` on the coreutils oracle and stays). The walk mirrors
/// the handler's grammar (notably -t consuming the next word).
fn cp_declines(words: &[String]) -> bool {
    let mut no_more_flags = false;
    let mut index = 0;
    while index < words.len() {
        let arg = words[index].as_str();
        index += 1;
        if no_more_flags || arg == "-" || !arg.starts_with('-') {
            continue;
        }
        if arg == "--" {
            no_more_flags = true;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (typed, value) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (rest, None),
            };
            let entry = match resolve_long_option(typed, CP_LONG_OPTIONS) {
                LongResolution::Matched(entry) => entry,
                // Unknown and ambiguous words are the handler's to
                // diagnose (GNU diagnoses them too); a decline is
                // only for shapes GNU accepts but the emulation does
                // not implement.
                _ => continue,
            };
            if cp_long_option_declines(entry.name) {
                return true;
            }
            match entry.name {
                "update" => {
                    // Only the implemented `older` semantics stay
                    // (a bare --update is `older` on the oracle);
                    // all/none decline, and an unresolvable value
                    // declines so the real binary prints the argmatch
                    // diagnostic.
                    match value {
                        None => {}
                        Some(text) => match argmatch(text, CP_UPDATE_VALUES) {
                            ArgMatch::Matched("older", _) => {}
                            _ => return true,
                        },
                    }
                }
                "target-directory" if value.is_none() => {
                    index += 1;
                }
                _ => {}
            }
            continue;
        }
        let chars: Vec<char> = arg[1..].chars().collect();
        let mut position = 0;
        while position < chars.len() {
            match chars[position] {
                'l' | 's' | 'd' | 'P' | 'Z' | 'f' | 'S' | 'T' => return true,
                't' => {
                    // -t takes the rest of the cluster as its value,
                    // or the next word when it ends the cluster.
                    if position + 1 == chars.len() {
                        index += 1;
                    }
                    break;
                }
                _ => {}
            }
            position += 1;
        }
    }
    false
}

/// cp's help text, scoped to the forms this implementation honours.
///
/// Whether an rm operand's target IS the root directory, for the
/// preserve-root failsafe (rubash#1847). A bare symlink operand
/// names the link itself — GNU unlinks it and never follows it to
/// the target — so symlink metadata excludes it; a trailing slash
/// makes symlink_metadata resolve through the link, so a slashed
/// link to the root still counts. Identity is canonical-path
/// equality with the root's own mapping, which covers the `//`
/// spelling and symlink chains without any name matching.
fn rm_operand_resolves_to_root(target: &std::path::Path, root: &std::path::Path) -> bool {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => return false,
        Ok(_) => {}
        Err(_) => return false,
    }
    match (fs::canonicalize(target), fs::canonicalize(root)) {
        (Ok(target), Ok(root)) => target == root,
        _ => false,
    }
}

/// rm_operand_resolves_to_root's node form (rubash#3276), spent
/// only for an anchor-rooted operand: the string canonicalize
/// cannot walk through the dead component, so the verdict compares
/// identities instead — the operand's followed (dev, ino) against
/// the root node's, under the same symlink exclusion (a symlink
/// operand names the link, never the root). The (0, 0) identity is
/// the non-unix placeholder CpStat carries and never counts.
fn rm_node_resolves_to_root(node: &CpNode, root: &CpNode) -> bool {
    match node.symlink_stat() {
        Ok(stat) if stat.is_symlink => return false,
        Ok(_) => {}
        Err(_) => return false,
    }
    match (node.stat(), root.stat()) {
        (Ok(target), Ok(root)) => {
            (target.dev, target.ino) != (0, 0) && (target.dev, target.ino) == (root.dev, root.ino)
        }
        _ => false,
    }
}

/// The name the preserve-root diagnostic prints for an operand: the
/// walked path (fts) collapses a leading run of three or more
/// slashes to one, while a leading pair is preserved as its own
/// spelling — which is why `//` carries the ` (same as '/')` suffix
/// and `///` is reported as plain `/` (coreutils 9.4 probes).
fn rm_root_display_name(operand: &str) -> String {
    let leading = operand.bytes().take_while(|byte| *byte == b'/').count();
    if leading >= 3 {
        format!("/{}", &operand[leading..])
    } else {
        operand.to_string()
    }
}

/// cp quotes names with quotearg_colon: single quotes around the name, and
/// an embedded single quote becomes '\'' .
/// coreutils' last-component test for the rm dot refusal: trailing
/// slashes do not hide the component (`existing/../` and `./` still name
/// `..`/`.`); a bare root names the root, not a dot component.
fn rm_operand_is_dot_or_dotdot(operand: &str) -> bool {
    let normalized = operand.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    last == "." || last == ".."
}

fn cp_quoted_name(name: &str) -> String {
    let mut out = String::new();
    out.push('\u{27}');
    for ch in name.chars() {
        if ch == '\u{27}' {
            out.push('\u{27}');
            out.push('\u{5c}');
            out.push('\u{27}');
            out.push('\u{27}');
        } else {
            out.push(ch);
        }
    }
    out.push('\u{27}');
    out
}

/// cp's overwrite prompt. EOF or anything but a leading y/Y is a refusal.
fn cp_confirm_overwrite(target_display: &str) -> bool {
    use std::io::{BufRead, Write};
    let mut prompt = String::from("cp: overwrite ");
    prompt.push_str(&cp_quoted_name(target_display));
    prompt.push_str("? ");
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(prompt.as_bytes());
    let _ = stderr.flush();
    let mut answer = String::new();
    match std::io::stdin().lock().read_line(&mut answer) {
        Ok(0) => false,
        Ok(_) => answer.trim_start().starts_with(['y', 'Y']),
        Err(_) => false,
    }
}

/// cp without -p sets the destination's modification time to now. Rust's
/// fs::copy preserves the source's timestamps (it uses CopyFileW on
/// Windows), so the value must be reset explicitly; otherwise -u compares
/// against the stale source time instead of the copy time.
#[cfg(windows)]
fn cp_set_modified_now(target: &CpNode) {
    // At roots are unix-only; a windows target is always a Plain
    // node and its joined path is the name CreateFileW opens.
    let target_buf = target.eff_path();
    let target = target_buf.as_path();
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, SetFileTime};

    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

    // FILETIME counts 100-nanosecond intervals since 1601-01-01 in UTC,
    // while SystemTime is anchored at 1970-01-01. The 11644473600-second
    // offset converts between the two.
    const FILETIME_EPOCH_OFFSET_SECS: u64 = 11_644_473_600;
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = (duration.as_secs() + FILETIME_EPOCH_OFFSET_SECS) * 10_000_000
        + (duration.subsec_nanos() as u64) / 100;
    let mut wide: Vec<u16> = target.to_string_lossy().encode_utf16().collect();
    wide.push(0);

    let last_write = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if handle != INVALID_HANDLE_VALUE {
            SetFileTime(handle, std::ptr::null(), std::ptr::null(), &last_write);
            CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
fn cp_set_modified_now(_target: &CpNode) {}

/// -u/--update: skip the copy when the source is not strictly newer than
/// the destination. Missing metadata is not grounds for skipping.
fn cp_source_not_newer(source: &CpNode, target: &CpNode) -> bool {
    match (source.stat(), target.stat()) {
        (Ok(source_stat), Ok(target_stat)) => source_stat.modified <= target_stat.modified,
        _ => false,
    }
}

/// Per-invocation --preserve=links bookkeeping: source inode
/// identity → the first destination node it was copied to.
type CpLinkMap = std::collections::HashMap<(u64, u64), CpNode>;

/// The identity two names of one file share: (device, inode) on
/// unix, (volume serial, file index) on Windows. None where the
/// platform exposes neither (links preservation then degrades to
/// plain copies).
#[cfg(unix)]
fn cp_inode_key(source: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(source)
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn cp_inode_key(source: &std::path::Path) -> Option<(u64, u64)> {
    // std's MetadataExt::file_index is unstable (windows_by_handle);
    // the executor's handle-based identity helper is the stable
    // route and the same pair `[ a -ef b ]` compares.
    crate::executor::path::file_identity(source).map(|(serial, index)| (u64::from(serial), index))
}

#[cfg(not(any(unix, windows)))]
fn cp_inode_key(_source: &std::path::Path) -> Option<(u64, u64)> {
    None
}

/// rubash#3268 (d): the metadata the copy engine classifies by,
/// read through a CpNode. On unix it is the fstatat result widened
/// through u32 (st_mode and the S_IF* constants disagree in width
/// across libc targets — the (c) face's rule); off unix only the
/// std::fs::Metadata projections exist, and mode/dev/ino stay 0
/// (their consumers are unix-only or path-based there).
#[derive(Clone, Copy)]
pub(in crate::executor) struct CpStat {
    pub is_dir: bool,
    pub is_symlink: bool,
    // Unix-only consumers: copy_bytes_mixed, cp_apply_preserved, and chmod.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub mode: u32,
    pub dev: u64,
    pub ino: u64,
    pub accessed: SystemTime,
    pub modified: SystemTime,
}

fn cp_stat_from_metadata(metadata: &fs::Metadata) -> CpStat {
    #[cfg(unix)]
    let (mode, dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (metadata.mode(), metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let (mode, dev, ino) = (0, 0, 0);
    CpStat {
        is_dir: metadata.is_dir(),
        is_symlink: metadata.file_type().is_symlink(),
        mode,
        dev,
        ino,
        accessed: metadata.accessed().unwrap_or(SystemTime::UNIX_EPOCH),
        modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
    }
}

#[cfg(unix)]
fn cp_stat_from_libc(st: &libc::stat) -> CpStat {
    // The widenings are load-bearing off linux (macOS mode_t is u16,
    // dev_t is i32); linux clippy alone sees them as redundant.
    #[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
    {
        let mode = u32::from(st.st_mode);
        CpStat {
            is_dir: mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFDIR),
            is_symlink: mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFLNK),
            mode,
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            accessed: cp_stat_time(i64::from(st.st_atime), cp_stat_atime_nsec(st)),
            modified: cp_stat_time(i64::from(st.st_mtime), cp_stat_mtime_nsec(st)),
        }
    }
}

#[cfg(unix)]
fn cp_stat_time(sec: i64, nsec: i64) -> SystemTime {
    let nsec = nsec.clamp(0, 999_999_999) as u32;
    if sec >= 0 {
        SystemTime::UNIX_EPOCH + std::time::Duration::new(sec as u64, nsec)
    } else {
        // Pre-epoch stamps: the nanosecond part counts back from the
        // whole second, close enough for a class of files no copy in
        // the test corpus carries.
        SystemTime::UNIX_EPOCH - std::time::Duration::new(sec.unsigned_abs(), 0)
    }
}

#[cfg(all(
    unix,
    any(target_os = "android", all(target_os = "linux", target_env = "gnu"))
))]
// clippy::useless_conversion: the field is c_long (i64) on the 64-bit
// linux targets; the widening is real on armv7 bionic.
#[allow(clippy::useless_conversion)]
fn cp_stat_atime_nsec(st: &libc::stat) -> i64 {
    // glibc and bionic both flatten the nanoseconds into their own
    // field; its width follows the target's c_long (i32 on armv7).
    i64::from(st.st_atime_nsec)
}

#[cfg(all(
    unix,
    any(target_os = "android", all(target_os = "linux", target_env = "gnu"))
))]
// clippy::useless_conversion: see cp_stat_atime_nsec above.
#[allow(clippy::useless_conversion)]
fn cp_stat_mtime_nsec(st: &libc::stat) -> i64 {
    i64::from(st.st_mtime_nsec)
}

#[cfg(all(unix, target_os = "linux", not(target_env = "gnu")))]
fn cp_stat_atime_nsec(st: &libc::stat) -> i64 {
    // musl's C header keeps the timespec pair, but the libc crate
    // flattens the nanoseconds into their own field on every unix
    // target; its width follows the target's c_long.
    i64::from(st.st_atime_nsec)
}

#[cfg(all(unix, target_os = "linux", not(target_env = "gnu")))]
fn cp_stat_mtime_nsec(st: &libc::stat) -> i64 {
    i64::from(st.st_mtime_nsec)
}

#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
fn cp_stat_atime_nsec(st: &libc::stat) -> i64 {
    // Same flattening as the other arms: the libc crate exposes
    // st_atime_nsec (c_long), not the C header's st_atimespec pair.
    i64::from(st.st_atime_nsec)
}

#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
fn cp_stat_mtime_nsec(st: &libc::stat) -> i64 {
    i64::from(st.st_mtime_nsec)
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))
))]
fn cp_stat_atime_nsec(_st: &libc::stat) -> i64 {
    0
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))
))]
fn cp_stat_mtime_nsec(_st: &libc::stat) -> i64 {
    0
}

/// fstatat against an explicit (dirfd, relative path) pair — the
/// metadata primitive every At-root node operation stands on.
#[cfg(unix)]
fn cp_fstatat(
    fd: std::os::unix::io::RawFd,
    rel: &std::path::Path,
    follow: bool,
) -> io::Result<libc::stat> {
    let c_rel = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: fd is the caller's open directory handle (the anchor's
    // Arc<File> outlives the call through the CpNode's root clone);
    // fstatat with a relative path resolves against it and takes no
    // descriptor.
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    let rc = unsafe { libc::fstatat(fd, c_rel.as_ptr(), &mut st, flags) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

/// openat against an explicit (dirfd, relative path) pair. The
/// variadic mode goes as c_uint: darwin's mode_t is u16, which a
/// variadic call cannot take (E0617 — the (c) face's lesson); where
/// mode_t is already u32 the cast is the identity.
#[cfg(unix)]
fn cp_openat(
    fd: std::os::unix::io::RawFd,
    rel: &std::path::Path,
    flags: libc::c_int,
    mode: u32,
) -> io::Result<File> {
    use std::os::unix::io::FromRawFd;
    let c_rel = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: see cp_fstatat; the returned descriptor is owned by
    // the File constructed from it.
    let raw = unsafe {
        libc::openat(
            fd,
            c_rel.as_ptr(),
            flags | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(raw) })
}

/// rubash#3268 (d): one node of the emulated cp — a root resolved
/// once at the external_cp entry (Executor::cp_operand_root) plus
/// the descent below it. The engine programs only against nodes;
/// each operation dispatches on the root kind: Plain performs the
/// exact std::fs call the pre-face code performed on the joined
/// path, At performs the *at-family call against the anchor handle,
/// so the kernel walks the spelling from the session's inode. There
/// is one engine and two root resolutions — the same shape as
/// read_session_anchored's one function with two states.
#[derive(Clone)]
pub(in crate::executor) struct CpNode {
    root: CpRoot,
    /// Below the root for a Plain root ("" at the root itself); the
    /// FULL anchor-relative path for an At root (the root's operand
    /// rel, extended by descent).
    rel: std::path::PathBuf,
    /// The joined spelling — what diagnostics print. For an At node
    /// this is spelling-only: it names what the session would have
    /// printed, and is never opened (the display_path of an anchor
    /// node below its root extends the root's spelling textually,
    /// exactly the string the plain walk would have used).
    display: std::path::PathBuf,
}

impl CpNode {
    pub(in crate::executor) fn at_root(root: CpRoot) -> CpNode {
        let (rel, display) = match &root {
            CpRoot::Plain(path) => (std::path::PathBuf::new(), path.clone()),
            #[cfg(unix)]
            CpRoot::At { rel, spelling, .. } => (rel.clone(), spelling.clone()),
        };
        CpNode { root, rel, display }
    }

    pub(in crate::executor) fn child(&self, name: &std::ffi::OsStr) -> CpNode {
        CpNode {
            root: self.root.clone(),
            rel: self.rel.join(name),
            display: self.display.join(name),
        }
    }

    pub(in crate::executor) fn display_path(&self) -> &std::path::Path {
        &self.display
    }

    /// The joined path of a Plain node (root path + descent). Only
    /// Plain arms call it; for an At node it returns the diagnostic
    /// spelling, which no caller opens. The root itself returns its
    /// path unjoined — joining an empty descent would append a
    /// trailing slash, which stats a regular file as ENOTDIR.
    fn eff_path(&self) -> std::path::PathBuf {
        match &self.root {
            CpRoot::Plain(path) => {
                if self.rel.as_os_str().is_empty() {
                    path.clone()
                } else {
                    path.join(&self.rel)
                }
            }
            #[cfg(unix)]
            CpRoot::At { .. } => self.display.clone(),
        }
    }

    /// The anchor-relative path of an At node; an empty rel names
    /// the anchor directory itself.
    #[cfg(unix)]
    fn at_rel(&self) -> std::path::PathBuf {
        if self.rel.as_os_str().is_empty() {
            std::path::PathBuf::from(".")
        } else {
            self.rel.clone()
        }
    }

    fn is_plain(&self) -> bool {
        matches!(self.root, CpRoot::Plain(_))
    }

    pub(in crate::executor) fn stat(&self) -> io::Result<CpStat> {
        self.stat_follow(true)
    }

    pub(in crate::executor) fn symlink_stat(&self) -> io::Result<CpStat> {
        self.stat_follow(false)
    }

    fn stat_follow(&self, follow: bool) -> io::Result<CpStat> {
        match &self.root {
            CpRoot::Plain(_) => {
                let metadata = if follow {
                    fs::metadata(self.eff_path())?
                } else {
                    fs::symlink_metadata(self.eff_path())?
                };
                Ok(cp_stat_from_metadata(&metadata))
            }
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let st = cp_fstatat(dir.as_raw_fd(), &self.at_rel(), follow)?;
                Ok(cp_stat_from_libc(&st))
            }
        }
    }

    /// `stat()` with the failure reclassified to the verdict the
    /// path walk actually reached (rubash#3416). A walk dies
    /// ENOTDIR at the first intermediate component that is not a
    /// directory and ENOENT only when every intermediate component
    /// is a directory; the kernel reports that distinction
    /// natively (std carries it as ErrorKind::NotADirectory on
    /// unix), but the Windows face answers ERROR_PATH_NOT_FOUND
    /// for both shapes, and a diagnostic that collapses the raw
    /// error into a hardcoded ENOENT — as external_cp's operand
    /// gates did — prints the wrong class for `file/child`. When
    /// the raw error is a bare NotFound, re-derive the verdict:
    /// walk the node's proper ancestors deepest-first; the first
    /// one that stats as a NON-directory is where the walk died,
    /// while an existing directory ancestor means the missing
    /// component hangs directly under a directory and the raw
    /// NotFound stands.
    pub(in crate::executor) fn stat_classified(&self) -> io::Result<CpStat> {
        match self.stat() {
            Ok(stat) => Ok(stat),
            Err(error) => Err(self.classify_stat_error(error)),
        }
    }

    fn classify_stat_error(&self, error: io::Error) -> io::Error {
        if error.kind() != io::ErrorKind::NotFound {
            return error;
        }
        let not_a_directory = || io::Error::new(io::ErrorKind::NotADirectory, "Not a directory");
        match &self.root {
            CpRoot::Plain(_) => {
                let path = self.eff_path();
                for ancestor in path.ancestors().skip(1) {
                    match fs::metadata(ancestor) {
                        Ok(metadata) => {
                            return if metadata.is_dir() {
                                error
                            } else {
                                not_a_directory()
                            };
                        }
                        Err(_) => continue,
                    }
                }
                error
            }
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                // Proper prefixes of the anchor-relative path,
                // deepest first; running out of prefixes means no
                // existing ancestor contradicts the raw verdict
                // (the anchor itself is a directory by
                // construction), so the raw error stands.
                let mut prefix = self.at_rel();
                while prefix.pop() {
                    match cp_fstatat(dir.as_raw_fd(), &prefix, true) {
                        Ok(st) => {
                            #[allow(clippy::useless_conversion)]
                            let is_dir = u32::from(st.st_mode) & u32::from(libc::S_IFMT)
                                == u32::from(libc::S_IFDIR);
                            return if is_dir { error } else { not_a_directory() };
                        }
                        Err(_) => continue,
                    }
                }
                error
            }
        }
    }

    pub(in crate::executor) fn exists(&self) -> bool {
        self.stat().is_ok()
    }

    pub(in crate::executor) fn is_dir(&self) -> bool {
        self.stat().map(|st| st.is_dir).unwrap_or(false)
    }

    pub(in crate::executor) fn file_name(&self) -> Option<std::ffi::OsString> {
        match &self.root {
            CpRoot::Plain(_) => self.eff_path().file_name().map(|name| name.to_os_string()),
            #[cfg(unix)]
            CpRoot::At { .. } => match self.rel.components().next_back() {
                Some(std::path::Component::Normal(name)) => Some(name.to_os_string()),
                _ => None,
            },
        }
    }

    /// The node's directory entries as child nodes, in readdir
    /// order (callers sort, as the pre-face code sorted DirEntry).
    /// Entry-level read errors are skipped — the same disposition
    /// the pre-face filter_map(Result::ok) gave both call sites.
    pub(in crate::executor) fn read_dir_nodes(
        &self,
    ) -> io::Result<Vec<(std::ffi::OsString, CpNode)>> {
        match &self.root {
            CpRoot::Plain(_) => {
                let mut out = Vec::new();
                for entry in fs::read_dir(self.eff_path())? {
                    let Ok(entry) = entry else { continue };
                    let name = entry.file_name();
                    let child = self.child(&name);
                    out.push((name, child));
                }
                Ok(out)
            }
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::ffi::OsStringExt;
                use std::os::unix::io::{AsRawFd, IntoRawFd};
                let file = cp_openat(
                    dir.as_raw_fd(),
                    &self.at_rel(),
                    libc::O_RDONLY | libc::O_DIRECTORY,
                    0,
                )?;
                let raw = file.into_raw_fd();
                // SAFETY: raw is a freshly opened directory
                // descriptor; fdopendir takes ownership of it, and
                // closedir below releases it (and the descriptor).
                let dirp = unsafe { libc::fdopendir(raw) };
                if dirp.is_null() {
                    unsafe {
                        libc::close(raw);
                    }
                    return Err(io::Error::last_os_error());
                }
                let mut out = Vec::new();
                loop {
                    // SAFETY: dirp is the live stream from the
                    // fdopendir above; each returned dirent is
                    // copied out (its name) before the next call.
                    // A NULL return ends the walk — end of stream or
                    // a read error, which the callers' skip-entry
                    // disposition treats the same (the pre-face
                    // filter_map form could not surface it either).
                    let entry = unsafe { libc::readdir(dirp) };
                    if entry.is_null() {
                        break;
                    }
                    let name_c = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
                    let bytes = name_c.to_bytes();
                    if bytes == b"." || bytes == b".." {
                        continue;
                    }
                    let name = std::ffi::OsString::from_vec(bytes.to_vec());
                    let child = self.child(&name);
                    out.push((name, child));
                }
                unsafe {
                    libc::closedir(dirp);
                }
                Ok(out)
            }
        }
    }
    /// Whether this node's root is the anchor-relative form
    /// (rubash#3276: rm's preserve-root guard asks it to choose
    /// between the node verdict and the pre-face string verdict).
    pub(in crate::executor) fn is_at_root(&self) -> bool {
        #[cfg(unix)]
        {
            matches!(self.root, CpRoot::At { .. })
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// fs::create_dir's node form (single level — mkdir without
    /// -p; rubash#3276). The At arm is one mkdirat against the
    /// anchor: a create aimed INTO the dead directory fails there
    /// with the kernel's ENOENT, exactly the verdict GNU's forked
    /// mkdir child gets from the inherited inode, while a `..`
    /// escape creates in the real parent.
    pub(in crate::executor) fn create_dir(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::create_dir(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; mkdirat takes no
                // descriptor. The mode is fs::create_dir's own
                // 0o777 (pre-umask), passed as mode_t exactly as
                // mkdirat declares it (no variadic widening here).
                let rc = unsafe {
                    libc::mkdirat(dir.as_raw_fd(), c_rel.as_ptr(), 0o777 as libc::mode_t)
                };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    /// fs::remove_dir's node form (rmdir / rm -d; rubash#3276):
    /// unlinkat with AT_REMOVEDIR against the anchor.
    pub(in crate::executor) fn remove_dir(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::remove_dir(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; unlinkat takes no
                // descriptor. AT_REMOVEDIR is rmdir's flag form.
                let rc =
                    unsafe { libc::unlinkat(dir.as_raw_fd(), c_rel.as_ptr(), libc::AT_REMOVEDIR) };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    /// fs::remove_dir_all's node form (rm -r; rubash#3276). The
    /// Plain arm is std's own walk; the At arm restates it on
    /// nodes: a symlink node unlinks itself (never followed), a
    /// directory's children go first, then the directory itself.
    /// Read-side entry failures propagate, as std's do; entry-level
    /// read errors keep read_dir_nodes' skip disposition (the same
    /// one the cp enumeration runs under).
    pub(in crate::executor) fn remove_dir_all(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::remove_dir_all(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { .. } => {
                let st = self.symlink_stat()?;
                if st.is_symlink || !st.is_dir {
                    return self.remove_file();
                }
                for (_, child) in self.read_dir_nodes()? {
                    child.remove_dir_all()?;
                }
                self.remove_dir()
            }
        }
    }

    /// stamp_existing_operand's node form (touch; rubash#3276):
    /// existence is classified by the node's own following stat,
    /// then the stamp lands by utimensat — against AT_FDCWD with
    /// the joined path for a Plain node (the pre-face call itself,
    /// via stamp_existing_operand), against the anchor handle for
    /// an At node, so an operand in the dead directory's parent
    /// stamps where GNU's forked touch child stamps it.
    pub(in crate::executor) fn stamp_existing(
        &self,
        atime: Option<SystemTime>,
        mtime: Option<SystemTime>,
        make_times: &dyn Fn() -> std::fs::FileTimes,
    ) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => stamp_existing_operand(&self.eff_path(), atime, mtime, make_times),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                #[cfg(unix)]
                let _ = make_times;
                self.stat()?;
                touch_utimensat_at(dir.as_raw_fd(), &self.at_rel(), atime, mtime)
            }
        }
    }

    pub(in crate::executor) fn remove_file(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::remove_file(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; unlinkat takes no
                // descriptor. Flags 0 = unlink a non-directory.
                let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), c_rel.as_ptr(), 0) };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    #[cfg(unix)]
    pub(in crate::executor) fn open_read(&self) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => File::open(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(dir.as_raw_fd(), &self.at_rel(), libc::O_RDONLY, 0)
            }
        }
    }

    #[cfg(unix)]
    fn open_write(&self) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => File::options().write(true).open(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(dir.as_raw_fd(), &self.at_rel(), libc::O_WRONLY, 0)
            }
        }
    }

    /// File::create's node form (create-or-truncate, mode 0o666
    /// before the umask).
    pub(in crate::executor) fn create_empty(&self) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => File::create(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(
                    dir.as_raw_fd(),
                    &self.at_rel(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    0o666,
                )
            }
        }
    }

    /// fs::write's node form.
    pub(in crate::executor) fn write_bytes(&self, bytes: &[u8]) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::write(self.eff_path(), bytes),
            #[cfg(unix)]
            CpRoot::At { .. } => {
                use std::io::Write;
                let mut file = self.create_empty()?;
                file.write_all(bytes)
            }
        }
    }

    /// The (dirfd, relative path) pair a linkat call spends for
    /// this node: an At node names its anchor; a Plain node names
    /// AT_FDCWD with its joined path — absolute in every session
    /// shape that can reach a mixed pair, where AT_FDCWD ignores
    /// the descriptor and the path rules alone, exactly as
    /// fs::hard_link would resolve it.
    #[cfg(unix)]
    fn linkat_pair(&self) -> (std::os::unix::io::RawFd, std::path::PathBuf) {
        use std::os::unix::io::AsRawFd;
        match &self.root {
            CpRoot::At { dir, .. } => (dir.as_raw_fd(), self.at_rel()),
            CpRoot::Plain(_) => (libc::AT_FDCWD, self.eff_path()),
        }
    }

    /// Make `target` a hard link to this node (the --preserve=links
    /// repeat landing). A Plain pair keeps fs::hard_link exactly;
    /// any pair involving an At root goes through linkat.
    pub(in crate::executor) fn hard_link_to(&self, target: &CpNode) -> io::Result<()> {
        if self.is_plain() && target.is_plain() {
            return fs::hard_link(self.eff_path(), target.eff_path());
        }
        self.hard_link_mixed(target)
    }

    #[cfg(unix)]
    fn hard_link_mixed(&self, target: &CpNode) -> io::Result<()> {
        let (source_fd, source_rel) = self.linkat_pair();
        let (target_fd, target_rel) = target.linkat_pair();
        let c_source = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(
            source_rel.as_os_str(),
        ))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
        let c_target = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(
            target_rel.as_os_str(),
        ))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
        // SAFETY: both fds are open directory handles or AT_FDCWD
        // (see linkat_pair); linkat takes no ownership.
        let rc = unsafe {
            libc::linkat(
                source_fd,
                c_source.as_ptr(),
                target_fd,
                c_target.as_ptr(),
                0,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn hard_link_mixed(&self, _target: &CpNode) -> io::Result<()> {
        unreachable!("an At root exists only on unix")
    }

    /// Copy this node's bytes onto `target`, fs::copy's contract:
    /// create-or-truncate with the source's permission bits, then
    /// leave the destination carrying those bits. A Plain pair
    /// keeps fs::copy itself; any pair involving an At root streams
    /// through the two handles.
    pub(in crate::executor) fn copy_bytes_to(&self, target: &CpNode) -> io::Result<()> {
        if self.is_plain() && target.is_plain() {
            return fs::copy(self.eff_path(), target.eff_path()).map(|_| ());
        }
        self.copy_bytes_mixed(target)
    }

    #[cfg(unix)]
    fn copy_bytes_mixed(&self, target: &CpNode) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mut source = self.open_read()?;
        let source_mode = self.stat().map(|st| st.mode).unwrap_or(0o666);
        let mut created = target.create_with_mode(source_mode & 0o7777)?;
        io::copy(&mut source, &mut created)?;
        let _ = created.set_permissions(fs::Permissions::from_mode(source_mode & 0o7777));
        Ok(())
    }

    #[cfg(not(unix))]
    fn copy_bytes_mixed(&self, _target: &CpNode) -> io::Result<()> {
        unreachable!("an At root exists only on unix")
    }

    /// Create-or-truncate for copy_bytes_mixed: std::fs::OpenOptions
    /// with the mode for a Plain node, openat for an At node.
    #[cfg(unix)]
    fn create_with_mode(&self, mode: u32) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => {
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(mode)
                    .open(self.eff_path())
            }
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(
                    dir.as_raw_fd(),
                    &self.at_rel(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    mode,
                )
            }
        }
    }

    /// Follow this node one symlink hop, cp_copy_tree's canonicalize
    /// step restated on nodes: a Plain node names the canonical
    /// path; an At node reads the link text at the anchor and
    /// re-roots — an absolute text names a fresh Plain root (the
    /// kernel restarts its walk at /), a relative text resolves
    /// against the link's own directory under the same anchor, with
    /// the kernel performing the walk (the text is NOT normalized
    /// here; `..` inside it is the kernel's business, from the
    /// anchor inode). The depth cap in cp_copy_tree bounds chains
    /// and cycles exactly as the canonicalize recursion's did.
    pub(in crate::executor) fn resolve_link(&self) -> io::Result<CpNode> {
        match &self.root {
            CpRoot::Plain(_) => Ok(CpNode::at_root(CpRoot::Plain(fs::canonicalize(
                self.eff_path(),
            )?))),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::ffi::OsStringExt;
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                let mut buf = vec![0u8; 4096];
                let text = loop {
                    // SAFETY: dir is the anchor handle (see
                    // cp_fstatat); readlinkat writes at most buf.len()
                    // bytes and takes no descriptor.
                    let n = unsafe {
                        libc::readlinkat(
                            dir.as_raw_fd(),
                            c_rel.as_ptr(),
                            buf.as_mut_ptr() as *mut libc::c_char,
                            buf.len(),
                        )
                    };
                    if n < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if (n as usize) < buf.len() || buf.len() >= 65536 {
                        buf.truncate(n as usize);
                        break std::ffi::OsString::from_vec(buf);
                    }
                    buf.resize(buf.len() * 2, 0);
                };
                let text = std::path::PathBuf::from(text);
                if text.is_absolute() {
                    return Ok(CpNode::at_root(CpRoot::Plain(text)));
                }
                let mut node = self.clone();
                let parent = self
                    .rel
                    .parent()
                    .map(|parent| parent.to_path_buf())
                    .unwrap_or_default();
                node.rel = parent.join(&text);
                Ok(node)
            }
        }
    }

    /// The (dev, inode) identity --preserve=links keys on: the
    /// pre-face cp_inode_key for a Plain node; the fstatat pair for
    /// an At node.
    pub(in crate::executor) fn inode_key(&self) -> Option<(u64, u64)> {
        match &self.root {
            CpRoot::Plain(_) => cp_inode_key(&self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { .. } => self.stat().ok().map(|st| (st.dev, st.ino)),
        }
    }

    /// cp_apply_preserved's timestamp half through handles (the
    /// pre-face form tries a write handle, then a read one — a
    /// directory target only ever takes the second).
    #[cfg(unix)]
    pub(in crate::executor) fn set_file_times(
        &self,
        accessed: SystemTime,
        modified: SystemTime,
    ) -> io::Result<()> {
        let times = std::fs::FileTimes::new()
            .set_accessed(accessed)
            .set_modified(modified);
        if let Ok(file) = self.open_write() {
            if file.set_times(times).is_ok() {
                return Ok(());
            }
        }
        let file = self.open_read()?;
        file.set_times(times)
    }

    /// The mode half for a node whose peer is not Plain: fchmodat
    /// for an At node, std::fs::set_permissions for a Plain node in
    /// a mixed pair.
    #[cfg(unix)]
    pub(in crate::executor) fn set_mode_bits(&self, mode: u32) {
        match &self.root {
            CpRoot::Plain(_) => {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    fs::set_permissions(self.eff_path(), fs::Permissions::from_mode(mode & 0o7777));
            }
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                if let Ok(c_rel) =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                {
                    // SAFETY: see cp_fstatat; fchmodat takes no
                    // descriptor. Flags 0 follows links, as chmod
                    // does.
                    unsafe {
                        libc::fchmodat(
                            dir.as_raw_fd(),
                            c_rel.as_ptr(),
                            (mode & 0o7777) as libc::mode_t,
                            0,
                        );
                    }
                }
            }
        }
    }

    /// rubash#3448: the fallible twin of `set_mode_bits` — chmod's
    /// apply arm needs the failure, not a swallowed one. Under a
    /// dead cwd the node's stat succeeds through the anchor while
    /// the joined string path dies ENOENT at the dead component,
    /// so the apply must go through the node (fchmodat for an At
    /// node, std::fs::set_permissions for a Plain node) and the
    /// caller renders the raw errno — the fts verdict GNU reports
    /// (coreutils 9.4 src/chmod.c:231).
    #[cfg(unix)]
    pub(in crate::executor) fn set_mode_bits_checked(&self, mode: u32) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(self.eff_path(), fs::Permissions::from_mode(mode & 0o7777))
            }
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; fchmodat takes no
                // descriptor. Flags 0 follows links, as chmod
                // does.
                let rc = unsafe {
                    libc::fchmodat(
                        dir.as_raw_fd(),
                        c_rel.as_ptr(),
                        (mode & 0o7777) as libc::mode_t,
                        0,
                    )
                };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }
}

/// The Err a cp_copy_* site returns once its diagnostic is already
/// written to the command's stderr buffer: callers only test is_err
/// (the tree walk continues with the remaining siblings, GNU copy.c
/// copy_dir's `ok &=` shape), so the payload is never rendered
/// (rubash#3635).
fn cp_diagnosed() -> io::Error {
    io::Error::other("cp: failure already diagnosed")
}

/// Copy one non-directory node, honoring --preserve=links: a source
/// inode already copied in this invocation links the new destination to
/// the first copy instead of duplicating the bytes (the two
/// destinations then share an inode, mode and times included —
/// exactly GNU's result). Failures are diagnosed at the node itself,
/// GNU copy.c copy_internal style, so a tree walk can continue with
/// the siblings (rubash#3635).
fn cp_copy_file(
    source: &CpNode,
    target: &CpNode,
    preserve: CpPreserve,
    link_map: &mut CpLinkMap,
    stderr: &mut Vec<u8>,
) -> io::Result<()> {
    // copy.c copy_internal's overwrite gate: a non-directory source
    // never lands on an existing directory. The destination is
    // lstat'd — a symlink (even to a directory) is not S_ISDIR there,
    // so it falls through to the create, whose open then fails
    // against the linked directory.
    if target
        .symlink_stat()
        .map(|stat| stat.is_dir)
        .unwrap_or(false)
    {
        let _ = writeln!(
            stderr,
            "cp: cannot overwrite directory '{}' with non-directory",
            target.display_path().display()
        );
        return Err(cp_diagnosed());
    }
    if preserve.links {
        if let Some(key) = source.inode_key() {
            if let Some(first) = link_map.get(&key) {
                return first.hard_link_to(target).map_err(|error| {
                    // copy.c create_hard_link: dst named first, then
                    // the source it links to.
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create hard link '{}' to '{}': {}",
                        target.display_path().display(),
                        source.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                    cp_diagnosed()
                });
            }
            let copied = source.copy_bytes_to(target).map_err(|error| {
                let _ = writeln!(
                    stderr,
                    "cp: cannot create regular file '{}': {}",
                    target.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                cp_diagnosed()
            });
            if copied.is_ok() {
                link_map.insert(key, target.clone());
            }
            return copied;
        }
    }
    source.copy_bytes_to(target).map_err(|error| {
        let _ = writeln!(
            stderr,
            "cp: cannot create regular file '{}': {}",
            target.display_path().display(),
            crate::posix_errors::message(&error)
        );
        cp_diagnosed()
    })
}

/// cp -r: directories are created and walked in sorted entry order so the
/// result is deterministic. Symlinks are followed, which is cp's default
/// (without -d); the depth cap turns a link cycle into an error instead of
/// a stack overflow.
///
/// Diagnostics are emitted at the failing node, GNU copy.c
/// copy_internal style — `cannot create regular file` /
/// `cannot create directory` naming THAT node — and a failed child
/// does not stop its siblings, copy_dir's `ok &=` loop shape
/// (rubash#3635). Every Err returned here has already been written
/// to `stderr`; callers test is_err only.
fn cp_copy_tree(
    source: &CpNode,
    target: &CpNode,
    depth: usize,
    preserve: CpPreserve,
    link_map: &mut CpLinkMap,
    stderr: &mut Vec<u8>,
) -> io::Result<()> {
    if depth > 40 {
        let _ = writeln!(
            stderr,
            "cp: cannot stat '{}': Too many levels of symbolic links",
            source.display_path().display()
        );
        return Err(cp_diagnosed());
    }
    let metadata = match source.symlink_stat() {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = writeln!(
                stderr,
                "cp: cannot stat '{}': {}",
                source.display_path().display(),
                crate::posix_errors::message(&error)
            );
            return Err(cp_diagnosed());
        }
    };
    if metadata.is_symlink {
        return match source.resolve_link() {
            Ok(resolved) => cp_copy_tree(&resolved, target, depth + 1, preserve, link_map, stderr),
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "cp: cannot stat '{}': {}",
                    source.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                Err(cp_diagnosed())
            }
        };
    }
    if metadata.is_dir {
        // copy.c copy_internal's overwrite gate, lstat'd like dst_sb:
        // a directory source never lands on an existing
        // non-directory — a symlink counts as non-directory even
        // when it resolves to one.
        match target.symlink_stat() {
            Ok(stat) if !stat.is_dir => {
                let _ = writeln!(
                    stderr,
                    "cp: cannot overwrite non-directory '{}' with directory '{}'",
                    target.display_path().display(),
                    source.display_path().display()
                );
                return Err(cp_diagnosed());
            }
            // An existing directory takes the contents — the
            // `new_dst || !S_ISDIR(dst)` gate skips the mkdir.
            Ok(_) => {}
            Err(_) => {
                // mkdirat is single-level (copy.c): a missing
                // intermediate component is ENOENT, not a silent
                // create_dir_all.
                if let Err(error) = target.create_dir() {
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create directory '{}': {}",
                        target.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                    return Err(cp_diagnosed());
                }
            }
        }
        let mut entries = match source.read_dir_nodes() {
            Ok(entries) => entries,
            Err(error) => {
                // copy_dir's savedir failure is `cannot access`.
                let _ = writeln!(
                    stderr,
                    "cp: cannot access '{}': {}",
                    source.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                return Err(cp_diagnosed());
            }
        };
        entries.sort_by_key(|(name, _)| name.clone());
        let mut ok = true;
        for (name, child) in entries {
            if cp_copy_tree(
                &child,
                &target.child(&name),
                depth + 1,
                preserve,
                link_map,
                stderr,
            )
            .is_err()
            {
                ok = false;
            }
        }
        // GNU sets a copied directory's preserved attributes only after
        // its contents land, so child writes cannot clobber them.
        if preserve.mode || preserve.times {
            cp_apply_preserved(source, target, preserve.mode, preserve.times);
        }
        cp_apply_preserved_attributes(source, target, preserve);
        return if ok { Ok(()) } else { Err(cp_diagnosed()) };
    }
    cp_copy_file(source, target, preserve, link_map, stderr)?;
    if preserve.mode || preserve.times {
        cp_apply_preserved(source, target, preserve.mode, preserve.times);
    }
    cp_apply_preserved_attributes(source, target, preserve);
    Ok(())
}

/// One `--preserve`/`--no-preserve` attribute list (coreutils cp.c:
/// the bare --preserve means the default list
/// mode,ownership,timestamps; `all` names every attribute). Each
/// element resolves through argmatch — an element naming no
/// attribute, or an ambiguous prefix (the empty element above all),
/// is an error the caller reports with the measured diagnostic
/// (rubash#1941); nothing is silently dropped. Elements are NOT
/// trimmed (GNU's argmatch sees the space: `--preserve='mode,
/// timestamps'` fails on ' timestamps').
fn cp_apply_preserve_list(
    list: Option<&str>,
    preserve: &mut CpPreserve,
    value: bool,
) -> Result<(), CpBadAttribute> {
    let Some(list) = list else {
        preserve.mode = value;
        preserve.times = value;
        return Ok(());
    };
    for attr in list.split(',') {
        match argmatch(attr, CP_PRESERVE_VALUES) {
            ArgMatch::Matched(name, _) => match name {
                "mode" => preserve.mode = value,
                "timestamps" => preserve.times = value,
                "links" => preserve.links = value,
                "context" => preserve.context = value,
                "xattr" => preserve.xattr = value,
                // Ownership parses; an unprivileged GNU cp cannot
                // honor it either and skips it silently.
                "ownership" => {}
                "all" => preserve.set_all(value),
                _ => unreachable!("argmatch only returns table names"),
            },
            ArgMatch::Invalid => {
                return Err(CpBadAttribute {
                    text: attr.to_string(),
                    ambiguous: false,
                });
            }
            ArgMatch::Ambiguous => {
                return Err(CpBadAttribute {
                    text: attr.to_string(),
                    ambiguous: true,
                });
            }
        }
    }
    Ok(())
}

/// The xattr/context half of --preserve (rubash#1941): on unix the
/// attributes copy through the platform xattr store; Windows has no
/// xattr namespace and no SELinux context, so the flags are accepted
/// no-ops there (there is no GNU cp for Windows to diverge from).
fn cp_apply_preserved_attributes(source: &CpNode, target: &CpNode, preserve: CpPreserve) {
    #[cfg(unix)]
    {
        if source.is_plain() && target.is_plain() {
            if preserve.xattr {
                cp_copy_xattrs(&source.eff_path(), &target.eff_path(), false);
            }
            if preserve.context {
                cp_copy_xattrs(&source.eff_path(), &target.eff_path(), true);
            }
        } else {
            if preserve.xattr {
                cp_copy_xattrs_nodes(source, target, false);
            }
            if preserve.context {
                cp_copy_xattrs_nodes(source, target, true);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (source, target, preserve);
    }
}

/// The fd forms of the xattr shims below, for a node pair involving
/// an At root (there is no path to name). macOS takes the extra
/// position/options arguments here too.
#[cfg(all(unix, target_os = "macos"))]
unsafe fn xattr_list_fd(fd: libc::c_int, buf: *mut libc::c_char, size: usize) -> isize {
    unsafe { libc::flistxattr(fd, buf, size, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn xattr_list_fd(fd: libc::c_int, buf: *mut libc::c_char, size: usize) -> isize {
    unsafe { libc::flistxattr(fd, buf, size) }
}

#[cfg(all(unix, target_os = "macos"))]
unsafe fn xattr_get_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::fgetxattr(fd, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn xattr_get_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::fgetxattr(fd, name, value, size) }
}

#[cfg(all(unix, target_os = "macos"))]
unsafe fn xattr_set_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::fsetxattr(fd, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn xattr_set_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::fsetxattr(fd, name, value, size, 0) }
}

/// cp_copy_xattrs through the two nodes' handles — the same
/// best-effort walk, for a pair involving an At root.
#[cfg(unix)]
fn cp_copy_xattrs_nodes(source: &CpNode, target: &CpNode, context_only: bool) {
    use std::os::unix::io::AsRawFd;
    let Ok(source_file) = source.open_read() else {
        return;
    };
    let Ok(target_file) = target.open_read() else {
        return;
    };
    let source_fd = source_file.as_raw_fd();
    let target_fd = target_file.as_raw_fd();
    let size = unsafe { xattr_list_fd(source_fd, std::ptr::null_mut(), 0) };
    if size <= 0 {
        return;
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe {
        xattr_list_fd(
            source_fd,
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if size <= 0 {
        return;
    }
    names.truncate(size as usize);
    for name in names.split(|byte| *byte == 0) {
        if name.is_empty() || (context_only && name != b"security.selinux") {
            continue;
        }
        let Ok(name_c) = std::ffi::CString::new(name) else {
            continue;
        };
        let value_size =
            unsafe { xattr_get_fd(source_fd, name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            continue;
        }
        let mut value = vec![0u8; value_size as usize];
        let got = unsafe {
            xattr_get_fd(
                source_fd,
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut libc::c_void,
                value.len(),
            )
        };
        if got < 0 {
            continue;
        }
        value.truncate(got as usize);
        unsafe {
            xattr_set_fd(
                target_fd,
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
            );
        }
    }
}

/// The xattr syscalls take extra position/options arguments on
/// macOS; these shims fold them to zero so the copy walk below is
/// shared across unix flavors.
#[cfg(all(unix, target_os = "macos"))]
unsafe fn xattr_list(path: *const libc::c_char, buf: *mut libc::c_char, size: usize) -> isize {
    unsafe { libc::listxattr(path, buf, size, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn xattr_list(path: *const libc::c_char, buf: *mut libc::c_char, size: usize) -> isize {
    unsafe { libc::listxattr(path, buf, size) }
}

#[cfg(all(unix, target_os = "macos"))]
unsafe fn xattr_get(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::getxattr(path, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn xattr_get(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::getxattr(path, name, value, size) }
}

#[cfg(all(unix, target_os = "macos"))]
unsafe fn xattr_set(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::setxattr(path, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn xattr_set(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::setxattr(path, name, value, size, 0) }
}

/// Best-effort xattr copy (the same stance cp_apply_preserved takes
/// for mode/times: preservation failures do not fail the copy). With
/// CONTEXT_ONLY, only the SELinux context attribute moves — that is
/// what --preserve=context amounts to (lgetfilecon/lsetfilecon);
/// otherwise every listed attribute moves, security.selinux
/// included, as gnulib's xattr_copy does.
#[cfg(unix)]
fn cp_copy_xattrs(source: &std::path::Path, target: &std::path::Path, context_only: bool) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(source_c) = CString::new(source.as_os_str().as_bytes()) else {
        return;
    };
    let Ok(target_c) = CString::new(target.as_os_str().as_bytes()) else {
        return;
    };
    let size = unsafe { xattr_list(source_c.as_ptr(), std::ptr::null_mut(), 0) };
    if size <= 0 {
        return;
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe {
        xattr_list(
            source_c.as_ptr(),
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if size <= 0 {
        return;
    }
    names.truncate(size as usize);
    for name in names.split(|byte| *byte == 0) {
        if name.is_empty() || (context_only && name != b"security.selinux") {
            continue;
        }
        let Ok(name_c) = CString::new(name) else {
            continue;
        };
        let value_size =
            unsafe { xattr_get(source_c.as_ptr(), name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            continue;
        }
        let mut value = vec![0u8; value_size as usize];
        let got = unsafe {
            xattr_get(
                source_c.as_ptr(),
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut libc::c_void,
                value.len(),
            )
        };
        if got < 0 {
            continue;
        }
        value.truncate(got as usize);
        unsafe {
            xattr_set(
                target_c.as_ptr(),
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
            );
        }
    }
}

/// niubash#533: stamp a copy destination with the source's attributes
/// for `cp -p`/`-a`/`--preserve`. Times go on before the mode so a
/// restrictive preserved mode cannot block the timestamp write on
/// handle-based platforms; failures are ignored — preservation is
/// best-effort exactly where GNU's is (unprivileged ownership).
fn cp_apply_preserved(source: &CpNode, target: &CpNode, mode: bool, times: bool) {
    if source.is_plain() && target.is_plain() {
        cp_apply_preserved_paths(&source.eff_path(), &target.eff_path(), mode, times);
        // load-bearing on unix: the cfg(unix) metadata block below must
        // not also run for plain copies (clippy sees a needless tail
        // return on windows-only builds).
        #[allow(clippy::needless_return)]
        return;
    }
    #[cfg(unix)]
    {
        let Ok(st) = source.stat() else {
            return;
        };
        if times {
            let _ = target.set_file_times(st.accessed, st.modified);
        }
        if mode {
            target.set_mode_bits(st.mode);
        }
    }
}

fn cp_apply_preserved_paths(
    source: &std::path::Path,
    target: &std::path::Path,
    mode: bool,
    times: bool,
) {
    let Ok(meta) = fs::metadata(source) else {
        return;
    };
    if times {
        let file_times = std::fs::FileTimes::new()
            .set_accessed(meta.accessed().unwrap_or(SystemTime::UNIX_EPOCH))
            .set_modified(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        // SetFileTime needs a write-attributes handle on Windows while
        // futimens accepts a read-only one on Unix; try both shapes.
        let stamped = File::options()
            .write(true)
            .open(target)
            .and_then(|file| file.set_times(file_times))
            .is_ok()
            || File::open(target)
                .and_then(|file| file.set_times(file_times))
                .is_ok();
        let _ = stamped;
    }
    if mode {
        let _ = fs::set_permissions(target, meta.permissions());
    }
}

/// GNU cat -v: display control characters using `^` notation and high-bit
/// bytes with `M-` prefix (coreutils cat.c cat_main + simple_cat). TAB and
/// LF pass through unchanged unless -T/-E are also given.
pub(in crate::executor) fn cat_v_filter(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len());
    for &byte in input {
        match byte {
            0x09 | 0x0a => output.push(byte),
            0x00..=0x08 | 0x0b..=0x1f => {
                output.push(b'^');
                output.push(byte + 0x40);
            }
            0x7f => {
                output.push(b'^');
                output.push(b'?');
            }
            0x80..=0xff => {
                output.extend_from_slice(b"M-");
                let low = byte & 0x7f;
                match low {
                    0x09 | 0x0a => output.push(low),
                    0x00..=0x08 | 0x0b..=0x1f => {
                        output.push(b'^');
                        output.push(low + 0x40);
                    }
                    0x7f => {
                        output.push(b'^');
                        output.push(b'?');
                    }
                    _ => output.push(low),
                }
            }
            _ => output.push(byte),
        }
    }
    output
}

/// GNU coreutils cat option model (rubash#415). Byte-for-byte behavioral
/// reference: WSL GNU coreutils 9.4 `/usr/bin/cat` probes
/// (target/i415/gnu-matrix.out, corners/corners2/perm/order2 probes,
/// 2026-10-02), which carry the observable cat.c contract:
/// * `-b' beats `-n' in EVERY argv order (`-nb', `-bn', `-n -b', `-b -n'
///   all number nonblank lines only — WSL probes, order2.sh).
/// * numbering is `%6d\t' right-aligned, grows past six digits, and does
///   NOT terminate a final line the input left unterminated.
/// * `-E'/`-A'/`-e' print `$' only where the input HAS a newline; an
///   unterminated final line gets neither `$' nor a newline.
/// * `-s' collapses runs of adjacent EMPTY lines to one (across operand
///   boundaries — the concatenated stream is one filter input).
/// * `-u' is accepted and ignored.
/// * GNU getopt permutes argv: `cat f -n' still numbers, `cat f -Z' still
///   reports the invalid option; `--' ends option parsing; a bare `-'
///   operand is stdin at that position.
#[derive(Default)]
pub(in crate::executor) struct CatOptions {
    /// -b/--number-nonblank: number non-empty lines only (wins over -n).
    number_nonblank: bool,
    /// -n/--number: number all lines.
    number_all: bool,
    /// -s/--squeeze-blank.
    squeeze_blank: bool,
    /// -v/--show-nonprinting (implied by -e/-t/-A).
    show_nonprinting: bool,
    /// -E/--show-ends (implied by -e/-A).
    show_ends: bool,
    /// -T/--show-tabs (implied by -t/-A).
    show_tabs: bool,
}

impl CatOptions {
    /// No transformation at all: the plain-concatenation fast path keeps
    /// its byte-identical passthrough (and the streaming stdin read).
    pub(in crate::executor) fn identity(&self) -> bool {
        !(self.number_nonblank
            || self.number_all
            || self.squeeze_blank
            || self.show_nonprinting
            || self.show_ends
            || self.show_tabs)
    }

    fn number_mode(&self) -> Option<CatNumbering> {
        if self.number_nonblank {
            Some(CatNumbering::Nonblank)
        } else if self.number_all {
            Some(CatNumbering::All)
        } else {
            None
        }
    }
}

enum CatNumbering {
    All,
    Nonblank,
}

/// GNU cat long-option table. Order is behavior-carrying: an ambiguous
/// abbreviation lists the possibilities in table order (`--numb' ->
/// "possibilities: '--number-nonblank' '--number'", `--show-' -> show-
/// nonprinting, show-ends, show-tabs, show-all — WSL 9.4 probes).
const CAT_LONG_OPTIONS: [(&str, &str); 9] = [
    ("number-nonblank", "b"),
    ("number", "n"),
    ("squeeze-blank", "s"),
    ("show-nonprinting", "v"),
    ("show-ends", "E"),
    ("show-tabs", "T"),
    ("show-all", "A"),
    ("help", ""),
    ("version", ""),
];

pub(in crate::executor) enum CatParsed<'a> {
    Options {
        options: CatOptions,
        /// Operand words in argv order (`-' operands included verbatim).
        operands: Vec<&'a String>,
    },
    /// `--help' / `--version': print the real binary's own text — not
    /// emulated, the caller falls through to the PATH subprocess.
    HelpOrVersion,
    /// Usage error: the two GNU diagnostic lines, exit status 1.
    Usage(String),
}

/// GNU getopt_long over cat's argv: short clusters (-benstuvAET), long
/// options with unambiguous-prefix matching, `--' terminator, `-'
/// operand, and argv permutation (options after operands still parse).
/// `cmd.words` is pure argv: the parser has already separated every
/// redirection into the node's redirect fields (execute_cmd.c builds
/// the child's argv from the word list alone; redirections travel in
/// their own list), so no word here is redirect syntax — a word that
/// happens to spell a redirect target, or a quoted `>`/`<`, is a
/// genuine operand. This parser therefore never re-derives
/// redirections from word text. An earlier classifier did (dropping
/// any word equal to a redirect target, and any word shaped like a
/// redirect operator plus the word after it), which silently emptied
/// the operand list of `cat out >> out`: the serve fell through to
/// the no-operand stdin drain and blocked on fd 0 (rubash#4180), and
/// `cat '>' f` lost both operands the same way.
/// Shared owner: both the simple-command path (external_cat) and the
/// inline pipeline stage arm parse through this one function
/// (niubash#165 — a second, option-dropping parser there lost -n/-s/-E
/// on pipe input).
pub(in crate::executor) fn parse_cat_argv(cmd: &CommandNode) -> CatParsed<'_> {
    let program = cmd.words.first().map(String::as_str).unwrap_or("cat");
    let mut options = CatOptions::default();
    let mut operands: Vec<&String> = Vec::new();
    let mut options_done = false;
    for word in cmd.words.iter().skip(1) {
        if !options_done && word.starts_with("--") && word.len() > 2 {
            let name = &word[2..];
            // Exact match wins even when the name is also a prefix of a
            // longer option (GNU getopt_long).
            let mut matches: Vec<&str> = CAT_LONG_OPTIONS
                .iter()
                .filter(|(long, _)| *long == name)
                .map(|(long, _)| *long)
                .collect();
            if matches.is_empty() {
                matches = CAT_LONG_OPTIONS
                    .iter()
                    .filter(|(long, _)| long.starts_with(name))
                    .map(|(long, _)| *long)
                    .collect();
                if matches.len() > 1 {
                    let possibilities = matches
                        .iter()
                        .map(|long| format!("'--{long}'"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    return CatParsed::Usage(format!(
                        "{program}: option '--{name}' is ambiguous; possibilities: {possibilities}\nTry '{program} --help' for more information.\n"
                    ));
                }
            }
            let Some(long) = matches.first() else {
                return CatParsed::Usage(format!(
                    "{program}: unrecognized option '--{name}'\nTry '{program} --help' for more information.\n"
                ));
            };
            match *long {
                "number-nonblank" => options.number_nonblank = true,
                "number" => options.number_all = true,
                "squeeze-blank" => options.squeeze_blank = true,
                "show-nonprinting" => options.show_nonprinting = true,
                "show-ends" => options.show_ends = true,
                "show-tabs" => options.show_tabs = true,
                "show-all" => {
                    options.show_nonprinting = true;
                    options.show_ends = true;
                    options.show_tabs = true;
                }
                "help" | "version" => return CatParsed::HelpOrVersion,
                _ => unreachable!("table is exhaustive"),
            }
            continue;
        }
        if !options_done && word == "--" {
            options_done = true;
            continue;
        }
        if !options_done && word.starts_with('-') && word.len() > 1 {
            for ch in word[1..].chars() {
                match ch {
                    'b' => options.number_nonblank = true,
                    'n' => options.number_all = true,
                    's' => options.squeeze_blank = true,
                    'v' => options.show_nonprinting = true,
                    'E' => options.show_ends = true,
                    'T' => options.show_tabs = true,
                    'e' => {
                        options.show_nonprinting = true;
                        options.show_ends = true;
                    }
                    't' => {
                        options.show_nonprinting = true;
                        options.show_tabs = true;
                    }
                    'A' => {
                        options.show_nonprinting = true;
                        options.show_ends = true;
                        options.show_tabs = true;
                    }
                    'u' => {}
                    other => {
                        return CatParsed::Usage(format!(
                            "{program}: invalid option -- '{other}'\nTry '{program} --help' for more information.\n"
                        ));
                    }
                }
            }
            continue;
        }
        operands.push(word);
    }
    CatParsed::Options { options, operands }
}

/// Apply the parsed cat formatting options to one complete byte stream
/// (the concatenation of all operands / stdin — GNU's line filters see
/// one stream, so a squeeze or numbering counter carries across operand
/// boundaries). Byte semantics fixed by the WSL 9.4 probes above.
pub(in crate::executor) fn cat_format(input: &[u8], options: &CatOptions) -> Vec<u8> {
    if options.identity() {
        return input.to_vec();
    }
    let numbering = options.number_mode();
    let mut output = Vec::with_capacity(input.len() + input.len() / 8);
    let mut number = 0u64;
    let mut previous_blank = false;
    let mut rest = input;
    while !rest.is_empty() {
        let (line, terminated, remainder) = match rest.iter().position(|&b| b == b'\n') {
            Some(index) => (&rest[..index], true, &rest[index + 1..]),
            None => (rest, false, &[][..]),
        };
        rest = remainder;
        let blank = terminated && line.is_empty();
        if options.squeeze_blank && blank && previous_blank {
            continue;
        }
        previous_blank = blank;
        match numbering {
            Some(CatNumbering::All) => {
                number += 1;
                let _ = write!(output, "{number:>6}\t");
            }
            Some(CatNumbering::Nonblank) if !blank => {
                number += 1;
                let _ = write!(output, "{number:>6}\t");
            }
            _ => {}
        }
        if options.show_tabs {
            let mut escaped = Vec::with_capacity(line.len());
            for &byte in line {
                if byte == b'\t' {
                    escaped.extend_from_slice(b"^I");
                } else {
                    escaped.push(byte);
                }
            }
            output.extend_from_slice(&cat_v_content(&escaped, options));
        } else {
            output.extend_from_slice(&cat_v_content(line, options));
        }
        if terminated {
            if options.show_ends {
                output.push(b'$');
            }
            output.push(b'\n');
        }
        // An unterminated final line gets neither `$' nor a newline
        // (WSL 9.4 probes: `cat -E f' / `cat -n f' with no trailing LF).
    }
    output
}

/// The show-nonprinting escape over one line's content bytes (LF cannot
/// occur; a TAB passes through literally — only -T/-A convert it, and
/// that replacement already happened before this runs).
fn cat_v_content(line: &[u8], options: &CatOptions) -> Vec<u8> {
    if options.show_nonprinting {
        cat_v_filter(line)
    } else {
        line.to_vec()
    }
}

impl Executor {
    /// GNU chmod: [options] mode file... The emulated mode bits live in
    /// __RUBASH_FILE_MODES so test -r/-w/-x observe them (Windows has no
    /// POSIX mode bits). Symbolic clauses [ugoa]*[+-=][rwxX]+ (comma
    /// separated) and octal modes are honored; unknown option-looking words
    /// that precede the mode are ignored the way coreutils skips -f/-R/-v.
    fn external_chmod(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636/#1726 narrowing (2026-10-27 ruling): the parse
        // below evaluates exactly one form — a bare MODE plus file
        // operands, with a mode made of plain rwx bits. Every option
        // is accepted but never applied (-R does not recurse, -c/-v
        // never print, --reference is swallowed and the following
        // word is misparsed as the mode), and whole mode classes are
        // silently mishandled (special bits masked off by `& 0o777`,
        // the `s`/`t` letters and copy classes rejected). Those
        // shapes decline to the real binary (chmod_declines) — and so
        // do invocations with no mode or no file operand, which the
        // emulation answered silently where GNU reports a missing
        // operand.
        if chmod_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        let mut mode: Option<&str> = None;
        let mut files: Vec<String> = Vec::new();
        // getopt_long semantics (coreutils chmod): the FIRST `--`
        // ends option scanning wherever it appears — before the mode,
        // between operands, or after the mode (rubash#3106). Every
        // later word is an operand: the first is the mode, the rest
        // are files, and a second `--` is an ordinary file name.
        let mut options_done = false;
        for arg in &cmd.words[1..] {
            if !options_done && arg == "--" {
                options_done = true;
                continue;
            }
            if mode.is_none() {
                if !options_done {
                    if matches!(arg.as_str(), "-f" | "-R" | "-v" | "-c") || arg.starts_with("--") {
                        continue;
                    }
                    if arg.starts_with('-')
                        && arg.len() > 1
                        && arg[1..].chars().all(|ch| "fRvc".contains(ch))
                    {
                        continue;
                    }
                }
                mode = Some(arg);
                continue;
            }
            files.push(arg.clone());
        }
        let Some(mode) = mode else {
            self.exit_code = 0;
            return Ok(true);
        };
        let mut failures = 0usize;
        // coreutils diagnostics are the emulated command's own stderr and
        // must honor the command's redirections (rubash#1372:
        // `chmod ... >f 2>&1` creates f holding the message); buffer them
        // and flush through the builtin output router at the end.
        let mut stderr: Vec<u8> = Vec::new();
        for file in &files {
            let windows =
                crate::executor::path::shell_path_to_windows(file, &self.shell_state.env_vars)
                    .to_string_lossy()
                    .to_string();
            // Resolve the host path once: unix applies the mode to the real
            // inode below, windows syncs the readonly attribute.
            let host = if std::path::Path::new(&windows).is_absolute() {
                std::path::PathBuf::from(&windows)
            } else {
                // G-02: relative operands anchor at the session cwd.
                self.shell_state.cwd.join(&windows)
            };
            // rubash#3425: route the operand stat through the CpNode
            // machinery — the same root external_cp builds
            // (cp_operand_root: an anchor-relative root under a
            // dead cwd, else the plain joined path) — so the
            // failure class comes from the path walk instead of a
            // hardcoded ENOENT text. GNU chmod reports fts's errno
            // verbatim (coreutils 9.4 src/chmod.c:231 `cannot
            // access` with ent->fts_errno): the walk dies ENOTDIR
            // at the first non-directory component.
            let node = CpNode::at_root(self.cp_operand_root(std::path::Path::new(&windows), &host));
            // Base mode for symbolic clauses: unix reads the file's real
            // inode mode (coreutils chmod(1) applies `+x`/`-w` clauses to
            // the file's current mode via chmod(2)); windows keeps the
            // emulated store, which is the only mode source there.
            #[cfg(unix)]
            let (base, is_dir) = {
                node.stat()
                    .map(|stat| (stat.mode, stat.is_dir))
                    .unwrap_or((0o644, false))
            };
            #[cfg(not(unix))]
            let base = crate::builtins::test::emulated_file_mode(file, &self.shell_state.env_vars)
                .unwrap_or_else(|| self.default_emulated_mode(&windows));
            #[cfg(not(unix))]
            let is_dir = node.stat().map(|stat| stat.is_dir).unwrap_or(false);
            match apply_chmod_mode(
                base,
                mode,
                current_umask(&self.shell_state.env_vars),
                is_dir,
            ) {
                Some(new_mode) => {
                    // rubash#3425: the operand stat is the node's
                    // classified stat: a walk that dies at a
                    // non-directory component reports ENOTDIR, a
                    // genuinely missing component ENOENT — the same
                    // verdict #3416 built for cp, generalized here
                    // to the plain host path via the node machinery.
                    let classified = node.stat_classified();
                    #[cfg(unix)]
                    {
                        // coreutils chmod(1) -> chmod(2): the real inode mode
                        // is the single source of truth on unix; the readonly
                        // attribute + emulated store below is the Windows
                        // port (no POSIX mode bits there).
                        //
                        // rubash#3448: the apply itself must go through
                        // the node, not the joined string path: under a
                        // dead cwd the node's stat succeeds through the
                        // anchor while `metadata(&host)` /
                        // `set_permissions(&host)` die ENOENT on the
                        // dead component, so the mode never landed even
                        // though the classification was right. fchmodat
                        // against the anchor is the walk GNU's forked
                        // child gets.
                        match classified {
                            Ok(_) => {
                                if let Err(error) = node.set_mode_bits_checked(new_mode) {
                                    failures += 1;
                                    writeln!(
                                        stderr,
                                        "chmod: cannot access '{}': {}",
                                        file,
                                        crate::posix_errors::message(&error)
                                    )?;
                                }
                            }
                            Err(error) => {
                                failures += 1;
                                writeln!(
                                    stderr,
                                    "chmod: cannot access '{}': {}",
                                    file,
                                    crate::posix_errors::message(&error)
                                )?;
                            }
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        // DrvFs/WSL materializes exactly one POSIX permission
                        // bit: stripping all write bits sets the Windows readonly
                        // attribute, so `>file`/`>>file` fail EACCES like under
                        // GNU-on-WSL (redir12.sub). Sync it for every real path —
                        // relative names resolve against the drive-relative cwd.
                        match classified {
                            Ok(_) => match std::fs::metadata(&host) {
                                Ok(metadata) => {
                                    let readonly = new_mode & 0o222 == 0;
                                    let mut permissions = metadata.permissions();
                                    if permissions.readonly() != readonly {
                                        permissions.set_readonly(readonly);
                                        if std::fs::set_permissions(&host, permissions).is_err() {
                                            failures += 1;
                                        }
                                    }
                                }
                                Err(raw) => {
                                    // The node stat just succeeded
                                    // (a race): keep the raw verdict,
                                    // unclassified.
                                    failures += 1;
                                    writeln!(
                                        stderr,
                                        "chmod: cannot access '{}': {}",
                                        file,
                                        crate::posix_errors::message(&raw)
                                    )?;
                                }
                            },
                            Err(error) => {
                                failures += 1;
                                writeln!(
                                    stderr,
                                    "chmod: cannot access '{}': {}",
                                    file,
                                    crate::posix_errors::message(&error)
                                )?;
                            }
                        }
                        // DrvFs does not support POSIX mode bits (GNU on WSL
                        // leaves files 0777 after `chmod -x`), so only non-drive
                        // paths get the emulated mode store; drive paths keep the
                        // `test -x` existence fallback (posix2 negative -x).
                        let is_drive = windows.len() >= 2
                            && windows.as_bytes()[1] == b':'
                            && windows.as_bytes()[0].is_ascii_alphabetic();
                        if !is_drive
                            && !windows.starts_with("\\\\wsl$")
                            && !windows.starts_with("//wsl$")
                        {
                            store_emulated_file_mode(
                                &mut self.shell_state.env_vars,
                                &windows,
                                new_mode,
                            );
                        }
                    }
                }
                None => {
                    failures += 1;
                    writeln!(stderr, "chmod: invalid mode: '{}'", mode)?;
                }
            }
        }
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        self.exit_code = i32::from(failures > 0 || files.is_empty());
        Ok(true)
    }

    /// Default rwx bits for a file never chmod'd: readable and writable like
    /// a fresh Windows file; executable only for extension-based executables
    /// (GNU-on-Linux would say not executable for a fresh text file).
    /// Windows-port-only: unix bases symbolic clauses on the real inode mode.
    #[cfg_attr(unix, allow(dead_code))]
    fn default_emulated_mode(&self, windows: &str) -> u32 {
        let executable = std::path::Path::new(windows)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "exe" | "com" | "bat" | "cmd"
                )
            })
            .unwrap_or(false);
        let mut mode = 0o600u32;
        if executable {
            mode |= 0o111;
        }
        mode
    }
}

/// The shell's current umask for applet mode computations: the tracked
/// `__RUBASH_UMASK` when the builtin set one, else the live process mask
/// (the builtin keeps the two in sync on unix).
fn current_umask<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> u32 {
    if let Some(mask) = env_vars
        .get("__RUBASH_UMASK")
        .and_then(|value| u32::from_str_radix(value, 8).ok())
    {
        return mask & 0o777;
    }
    #[cfg(unix)]
    {
        let mask = unsafe { libc::umask(0) };
        unsafe { libc::umask(mask) };
        (mask as u32) & 0o777
    }
    #[cfg(not(unix))]
    {
        0o022
    }
}

/// rubash#1636/#1726: whether a chmod invocation uses a shape the
/// emulation does not implement — see external_chmod's header. The
/// scan mirrors the handler's own classification (options and the
/// mode come before file operands; `--` makes the next word the mode
/// whatever it looks like) and judges only shape classes, never
/// individual cases.
fn chmod_declines(words: &[String]) -> bool {
    let mut mode: Option<&str> = None;
    let mut files = 0usize;
    let mut after_terminator = false;
    for word in words {
        let arg = word.as_str();
        if mode.is_some() {
            // The first `--` is the option terminator even after the
            // mode (getopt_long, rubash#3106): it is not a file, so
            // `chmod 600 --` keeps files == 0 and declines to the real
            // binary's missing-operand diagnostic. A second `--` is
            // an ordinary file operand.
            if arg == "--" && !after_terminator {
                after_terminator = true;
                continue;
            }
            files += 1;
            continue;
        }
        if after_terminator {
            mode = Some(arg);
            if chmod_mode_declines(arg) {
                return true;
            }
            continue;
        }
        if arg == "--" {
            after_terminator = true;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            // Every option declines: the short letters the handler
            // parses (-f/-R/-v/-c) are accepted but never applied,
            // and every long option is swallowed the same way.
            return true;
        }
        mode = Some(arg);
        if chmod_mode_declines(arg) {
            return true;
        }
    }
    mode.is_none() || files == 0
}

/// rubash#1726: whether one chmod MODE operand needs semantics the
/// emulation's evaluator does not have — an octal value carrying
/// special bits (setuid/setgid/sticky) the emulation silently masks
/// off with `& 0o777`, or a symbolic clause using the `s`/`t`
/// permission letters, a copy class (`u`/`g`/`o` in the permission
/// slot), or more than one operator. GNU coreutils chmod evaluates
/// all of these (modechange.c), so the invocation declines instead
/// of answering wrongly or failing a legal mode.
fn chmod_mode_declines(mode: &str) -> bool {
    if !mode.is_empty() && mode.chars().all(|ch| ch.is_ascii_digit()) {
        // Octal form (a digit string with 8/9 is invalid in both
        // implementations and stays on the emulation's error path).
        return u32::from_str_radix(mode, 8)
            .map(|value| value > 0o777)
            .unwrap_or(false);
    }
    for clause in mode.split(',') {
        let chars: Vec<char> = clause.chars().collect();
        let mut index = 0;
        while index < chars.len() && matches!(chars[index], 'u' | 'g' | 'o' | 'a') {
            index += 1;
        }
        let mut operators = 0;
        while index < chars.len() {
            if !matches!(chars[index], '+' | '-' | '=') {
                break;
            }
            operators += 1;
            if operators > 1 {
                return true;
            }
            index += 1;
            // A copy class is a lone u/g/o in the permission slot.
            if index < chars.len()
                && matches!(chars[index], 'u' | 'g' | 'o')
                && (index + 1 == chars.len() || matches!(chars[index + 1], '+' | '-' | '='))
            {
                return true;
            }
            while index < chars.len() && matches!(chars[index], 'r' | 'w' | 'x' | 'X') {
                index += 1;
            }
            if index < chars.len() && matches!(chars[index], 's' | 't') {
                return true;
            }
            if index < chars.len() && !matches!(chars[index], '+' | '-' | '=') {
                break;
            }
        }
    }
    false
}

/// Apply one chmod MODE operand (octal or symbolic clauses) to BASE.
fn apply_chmod_mode(base: u32, mode: &str, umask: u32, is_dir: bool) -> Option<u32> {
    let trimmed = mode.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_ascii_digit()) && trimmed.len() <= 4 {
        return u32::from_str_radix(trimmed, 8)
            .ok()
            .map(|value| value & 0o777);
    }
    let mut current = base;
    for clause in trimmed.split(',') {
        let mut chars = clause.chars().peekable();
        let mut who = 0u32;
        let mut who_seen = false;
        while let Some(&ch) = chars.peek() {
            let bit = match ch {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                'a' => 0o777,
                _ => break,
            };
            who |= bit;
            who_seen = true;
            chars.next();
        }
        if !who_seen {
            who = 0o777;
        }
        let op = chars.next()?;
        if !matches!(op, '+' | '-' | '=') {
            return None;
        }
        let mut perms = 0u32;
        while let Some(&ch) = chars.peek() {
            match ch {
                'r' => perms |= 0o444,
                'w' => perms |= 0o222,
                'x' => perms |= 0o111,
                'X' => {
                    // coreutils modechange.c mode_adjust: X grants
                    // execute only for a directory, or when the
                    // file's ORIGINAL mode (BASE, before this
                    // invocation's clauses) already has some execute
                    // bit — never for modes an earlier clause of the
                    // same string just created (rubash#1943).
                    if is_dir || (base & 0o111) != 0 {
                        perms |= 0o111;
                    }
                }
                _ => return None,
            }
            chars.next();
        }
        if chars.next().is_some() {
            return None;
        }
        // coreutils modechange.c (the omitted-who rule, POSIX chmod):
        // a clause that names no who is masked by the umask — its
        // permission bits are ANDed with ~umask before the operator
        // applies, for '+', '-' and '=' alike (rubash#1478: umask 007
        // `chmod +x` on 0660 must yield 0770, not 0771; measured
        // coreutils: `-w` on 0777 yields 0557, `=r` yields 0440).
        let effective = if who_seen { perms } else { perms & !umask };
        match op {
            '+' => {
                current |= who & effective;
            }
            '-' => {
                current &= !(who & effective);
            }
            '=' => {
                current = (current & !who) | (who & effective);
            }
            _ => return None,
        }
    }
    Some(current & 0o777)
}

/// Windows-port-only emulated mode store: unix chmod writes the real inode
/// mode instead (PermissionsExt::set_mode above).
#[cfg_attr(unix, allow(dead_code))]
fn store_emulated_file_mode(env_vars: &mut VarTable, windows: &str, mode: u32) {
    let key = crate::builtins::test::EMULATED_FILE_MODES;
    let entries = env_vars.get(key).cloned().unwrap_or_default();
    let mut kept: Vec<String> = entries
        .split(DATA_DOLLAR)
        .filter(|entry| {
            !entry.is_empty()
                && entry
                    .rsplit_once('=')
                    .map(|(path, _)| path != windows)
                    .unwrap_or(true)
        })
        .map(str::to_string)
        .collect();
    kept.push(format!("{}={:o}", windows, mode));
    env_vars.insert(key.to_string(), kept.join(DATA_DOLLAR_STR));
}
