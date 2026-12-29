use super::*;
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use crate::shell::var_table::VarTable;
use std::hash::BuildHasher;
use std::io::IsTerminal;

mod cat_sed_mkfifo;
mod cp_node;
mod cp_rm;
mod options_diag;

pub(in crate::executor) use cp_node::CpNode;
use options_diag::*;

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
        let was_stand_in = self.external_stand_in.replace(true);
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
                        self.external_stand_in.set(was_stand_in);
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
                        self.external_stand_in.set(was_stand_in);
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
        self.external_stand_in.set(was_stand_in);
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
