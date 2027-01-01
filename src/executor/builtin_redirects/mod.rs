mod net_and_stdio;

use super::*;

impl Executor {
    /// GNU redir.c do_redirection_internal, r_duplicating_input /
    /// r_duplicating_output arms (redir.c:1129-1210): the dup2 of the
    /// source fd happens for builtins too, and a closed source fails with
    /// EBADF ("N: Bad file descriptor", redirect status 1). fd 0/1/2 have
    /// no explicit fd-table entry when they hold the process's own stdio —
    /// those are always open; every other untracked or explicitly-closed
    /// fd is a bad descriptor (rubash's virtual fd table is the single
    /// source of truth, replacing the OS handle slot Windows exposes
    /// nondeterministically).
    pub(super) fn validate_builtin_dup_source(
        &self,
        cmd: &CommandNode,
        before: usize,
        source_fd: u32,
    ) -> Result<(), ExecuteError> {
        if source_fd <= 2 {
            return Ok(());
        }
        let open = matches!(
            self.fd_table.entries.get(&source_fd),
            Some(entry) if !entry.closed
        );
        if open {
            return Ok(());
        }
        // rubash#3991: an undo save earned by an earlier entry of
        // this list is a live descriptor at this position too (see
        // fd_walk_register_saves) — `read x 9<f 0<&10` dups the
        // save of fd 9 at slot 10.
        if self.in_list_save_open(cmd, before, source_fd) {
            return Ok(());
        }
        // rubash#2562: a binding EARLIER in this command's own list
        // also opens the source — GNU's one ordered walk
        // (redir.c:237 do_redirections) has applied it by the time
        // the dup runs, so `cmd 9<f <&9` and `: 9<f 10>&9` are
        // legal. in_list_binding resolves the winning entry
        // positionally, dup chains included; a Closed or unbound
        // verdict keeps the EBADF.
        match self.in_list_binding(cmd, before, source_fd) {
            crate::executor::external_setup::InListBinding::File(_)
            | crate::executor::external_setup::InListBinding::Other
            | crate::executor::external_setup::InListBinding::AmbientOf(_) => Ok(()),
            crate::executor::external_setup::InListBinding::Closed
            | crate::executor::external_setup::InListBinding::NotBound => {
                Err(ExecuteError::IoError(std::io::Error::other(format!(
                    "{source_fd}: Bad file descriptor"
                ))))
            }
        }
    }

    /// rubash#2562: the position of the list entry a structured
    /// mirror field (redirect_in / redirect_out) was projected
    /// from — the parser pushes the entry into cmd.redirects and
    /// clones it into the field, and the LAST matching entry is
    /// the projection source (a later assignment to the field
    /// overwrote it). Falls back to the whole list when no entry
    /// matches.
    pub(in crate::executor) fn redirect_list_position(
        &self,
        cmd: &CommandNode,
        redirect: &crate::parser::Redirect,
    ) -> usize {
        cmd.redirects
            .iter()
            .rposition(|entry| {
                entry.kind == redirect.kind
                    && entry.fd == redirect.fd
                    && entry.fd_var == redirect.fd_var
                    && entry.target_metadata.raw == redirect.target_metadata.raw
            })
            .unwrap_or(cmd.redirects.len())
    }

    /// GNU redir.c do_redirections (redir.c:260 do_redirection_internal)
    /// runs BEFORE the command body: every redirection in the list is
    /// opened in order, so a file target is created/truncated even when
    /// the command itself never writes to that descriptor, and a failed
    /// open aborts the command with the redirection_error diagnostic
    /// (redir.c:149-176) and status 1 — the setup is never skipped and
    /// its failure is never silent (rubash#1593). In-process execution
    /// funnels that never bind the command's redirects into the fd
    /// table — `execute_read` and the emulated external file builtins —
    /// call this walk for the open side effects alone: the command body
    /// keeps owning its fd 1/2 targets (it re-opens them when it
    /// actually writes), dup/close entries perform no open (their
    /// validation is the reject gate's), fd_var entries belong to
    /// apply_dynamic_fd_var_redirects, injected group redirects are
    /// already realized by the enclosing compound's bindings, and
    /// /dev/fd-style aliases resolve through the fd table instead of
    /// the filesystem. Returns Ok(true) when a failed open was
    /// diagnosed (routed like redir.c:135) and exit_code set to 1.
    pub(in crate::executor) fn apply_redirect_setup_side_effects(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        self.apply_redirect_setup_side_effects_tracked(cmd, None, false)
    }

    /// rubash#3828: the retained form for callers whose command goes
    /// on to the external spawn gate
    /// (`command_output_redirect_fails_with_preopened` /
    /// `apply_ordered_output_redirects`). The walk's plain-file opens
    /// are recorded into `pending_preopened_redirects` so the gate
    /// adopts each entry's ONE open instead of re-opening the path —
    /// a target created without owner-write (umask masking 0200)
    /// fails the second open EACCES although GNU's single
    /// do_redirections open succeeds (redir.c do_redirection_internal
    /// / redir_open). Callers that handle the command in-process keep
    /// the plain form: their mirror skips the recorded positions and
    /// never needs the File.
    pub(in crate::executor) fn apply_redirect_setup_side_effects_retained(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        self.apply_redirect_setup_side_effects_tracked(cmd, None, true)
    }

    fn apply_redirect_setup_side_effects_tracked(
        &mut self,
        cmd: &CommandNode,
        created: Option<&mut Vec<std::path::PathBuf>>,
        retain_opened: bool,
    ) -> Result<bool, ExecuteError> {
        if let Some(error) = self.redirect_setup_open_error(cmd, created, None, retain_opened)? {
            let mut line = Vec::new();
            let _ = writeln!(
                &mut line,
                "{}{}",
                self.error_prefix(),
                crate::posix_errors::message(&error)
            );
            let _ = self.write_redirect_diagnostic_routed(cmd, &line);
            self.exit_code = 1;
            return Ok(true);
        }
        Ok(false)
    }

    /// rubash#2692: the dispatch funnel's pregate form of the setup
    /// walk. The funnel runs the walk purely as a GATE — the
    /// dispatch's own machinery applies the redirects again when the
    /// builtin runs — so a file the probe CREATED must not survive a
    /// successful check: the second application would observe state
    /// GNU's single do_redirections never produces (concretely,
    /// `set -C > fresh.txt` — the probe created fresh.txt, `set`
    /// then armed noclobber, and the dispatch's walk refused to
    /// overwrite the probe's own file; rubash#1020's pin caught it).
    /// Candidates are the plain-file targets that did not exist
    /// before the walk; on success each still-empty regular file is
    /// removed again. On failure nothing is removed: GNU's ordered
    /// opens leave their creations/truncations behind when a later
    /// entry fails, and the gate's failure path is exactly that
    /// state. Truncation of a pre-existing file is likewise left
    /// standing, as GNU leaves it.
    pub(in crate::executor) fn pregate_redirect_open_check(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        // GNU opens each redirection once (redir.c do_redirections /
        // redir_open). For a builtin whose whole serving path is the
        // buffered-output walk, this gate's open can be that one open:
        // park the File for the walk to adopt
        // (take_pending_preopened) instead of creating or truncating
        // the target here and then again there. Nothing is re-opened,
        // so there is no creation to undo.
        if self.pregate_open_is_adopted(cmd) {
            let parked: Vec<usize> = self
                .pending_preopened_redirects
                .borrow()
                .keys()
                .copied()
                .collect();
            let failed = self.apply_redirect_setup_side_effects_retained(cmd)?;
            if failed {
                // The command will not run, so nothing adopts what
                // this walk parked: close it here and leave the
                // failure path as the unretained walk leaves it.
                self.pending_preopened_redirects
                    .borrow_mut()
                    .retain(|position, _| parked.contains(position));
            }
            return Ok(failed);
        }
        let mut created = Vec::new();
        let failed =
            self.apply_redirect_setup_side_effects_tracked(cmd, Some(&mut created), false)?;
        if !failed {
            for path in created {
                if let Ok(meta) = std::fs::metadata(&path) {
                    if meta.is_file() && meta.len() == 0 {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }
        Ok(failed)
    }

    /// Whether `cmd` runs a builtin that writes only through the
    /// buffered-output walk, which adopts parked preopened files.
    /// Other builtins (`set -C > new` among them) open by their own
    /// routes and must not meet a file this gate left behind. Under
    /// noclobber the gate keeps its probe-and-remove form: the later
    /// walks of a failing list report the refusal from their own
    /// opens.
    fn pregate_open_is_adopted(&self, cmd: &CommandNode) -> bool {
        cmd.words.first().is_some_and(|word| {
            (matches!(word.as_str(), "echo" | "printf")
                || (word == "exec" && exec_adopts_open(cmd)))
                && self.function_name_for_command_word(word).is_none()
                && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word)
        }) && !self.shell_state.env_vars.shell_option_enabled("noclobber")
    }

    /// Whether `cmd` is the `read` builtin with `redirect` as its whole
    /// redirect list, a plain `< word` on fd 0. `read` then takes the
    /// file this gate opened (`take_pending_preopened`) instead of
    /// opening the path again. A longer list keeps the separate probe:
    /// its later entries can move or close what this one opened.
    pub(in crate::executor) fn read_adopts_gate_open(
        &self,
        cmd: &CommandNode,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        cmd.redirects.len() == 1
            && redirect.kind == crate::parser::RedirectKind::Input
            && redirect.fd_var.is_none()
            && redirect.fd.is_none_or(|fd| fd == 0)
            && cmd.words.first().is_some_and(|word| {
                word.as_str() == "read"
                    && self.function_name_for_command_word(word).is_none()
                    && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word)
            })
    }

    /// Whether the gate left an open regular file for the entry at
    /// `position` (see `read_adopts_gate_open`).
    pub(in crate::executor) fn has_pending_preopened(&self, position: usize, target: &str) -> bool {
        self.pending_preopened_redirects
            .borrow()
            .get(&position)
            .is_some_and(|(recorded, _, _)| recorded == target)
    }

    /// rubash#3828: hand a walk-opened File to the bind walk through
    /// `pending_preopened_redirects`, keyed by the entry's
    /// `cmd.redirects` position.
    fn retain_preopened_file(
        &self,
        position: usize,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        file: crate::fd::RedirectFile,
    ) {
        let file_fd = self.preopened_file_fd(redirect, target, file);
        self.store_pending_preopened(position, target, file_fd);
    }

    /// Wrap a walk-opened File with the path its entry resolves to.
    pub(in crate::executor) fn preopened_file_fd(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        file: crate::fd::RedirectFile,
    ) -> std::rc::Rc<crate::executor::fd_table::FileFd> {
        let output_target = self.redirect_output_path_target(target);
        let path = self.session_path(match redirect {
            Some(redirect) => self.redirect_target_filesystem_path_for(redirect, &output_target),
            None => crate::executor::path::shell_path_to_windows_for_write(
                &output_target,
                &self.shell_state.env_vars,
            ),
        });
        crate::executor::fd_table::FileFd::from_filesystem_file(file, path)
    }

    /// rubash#4325: record that a setup walk of this command probed
    /// the entry at `position` successfully (probe AND limit gate —
    /// the caller records only after both pass), so the command's
    /// later walks skip the probe battery for it (see
    /// Executor::redirect_probe_verdicts).
    pub(in crate::executor) fn record_redirect_probe_verdict(
        &self,
        position: usize,
        target: &str,
        verdict: RedirectProbeVerdict,
    ) {
        self.redirect_probe_verdicts.borrow_mut().insert(
            position,
            (target.to_string(), self.preopened_generation.get(), verdict),
        );
    }

    /// Whether an earlier walk of this command already proved that the
    /// plain filesystem `< word` at `position` opens. GNU opens each
    /// redirection once (redir.c do_redirections -> redir_open); the
    /// later walks' read-only probes of a plain path repeat that open
    /// and add nothing. Fd-alias, device and net spellings keep their
    /// own probes: their answer depends on the position in the list.
    pub(in crate::executor) fn input_open_already_probed(
        &self,
        position: usize,
        target: &str,
    ) -> bool {
        redirect_target_fd(target).is_none()
            && matches!(
                crate::special_paths::classify_special_path(target),
                crate::special_paths::SpecialPathClass::Filesystem
            )
            && !crate::special_paths::is_net_redirect_target(target)
            && self.redirect_probe_verdict(position, target).is_some()
    }

    /// rubash#4325: the verdict an earlier walk of this command
    /// recorded for `position`, when it names the same target and
    /// belongs to the current preopened generation.
    pub(in crate::executor) fn redirect_probe_verdict(
        &self,
        position: usize,
        target: &str,
    ) -> Option<RedirectProbeVerdict> {
        let verdicts = self.redirect_probe_verdicts.borrow();
        match verdicts.get(&position) {
            Some((recorded, generation, verdict))
                if recorded == target && *generation == self.preopened_generation.get() =>
            {
                Some(*verdict)
            }
            _ => None,
        }
    }

    /// The open walk behind apply_redirect_setup_side_effects, minus the
    /// diagnostic: returns the first failed open's error (already in the
    /// `<target>: <strerror>` path_error shape the printing caller
    /// renders) or None when every plain entry opened. Callers that own
    /// a different failure channel — the no-output builtin pass, whose
    /// fd 0/1/2 failures travel as ExecuteError::IoError — use this form
    /// so an fd>=3 failure stays indistinguishable from a mirror-field
    /// failure (rubash#1665).
    pub(super) fn redirect_setup_open_error(
        &mut self,
        cmd: &CommandNode,
        mut created: Option<&mut Vec<std::path::PathBuf>>,
        mut opened_positions: Option<&mut std::collections::HashSet<usize>>,
        retain_opened: bool,
    ) -> Result<Option<io::Error>, ExecuteError> {
        use crate::parser::RedirectKind;
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            if redirect.fd_var.is_some()
                || crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                continue;
            }
            // rubash#3195: a heredoc / here-string entry names no
            // path (the filter below skips it), but GNU's walk still
            // fails its dup2 onto a redirector at/above the
            // RLIMIT_NOFILE soft limit (here_document_to_fd
            // materializes the body first, redir.c:1072; the dup2
            // fails EBADF at redir.c:1120). Gate it here, at its own
            // list position, without expanding its target word.
            if matches!(
                redirect.kind,
                RedirectKind::HereDoc | RedirectKind::HereString
            ) {
                let gate_fd = redirect.fd.unwrap_or(0);
                if self.redirect_fd_over_limit(gate_fd) {
                    return Ok(Some(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("{gate_fd}: Bad file descriptor"),
                    )));
                }
                continue;
            }
            // Only the open-performing kinds consult a filesystem target
            // here; heredoc / herestring / dup kinds name no path, so
            // expanding their target word would be a side effect of its
            // own (GNU never expands a heredoc delimiter at redirect
            // time either).
            match redirect.kind {
                RedirectKind::Output
                | RedirectKind::ClobberOutput
                | RedirectKind::CombinedOutput
                | RedirectKind::Append
                | RedirectKind::CombinedAppend
                | RedirectKind::Input
                | RedirectKind::ReadWrite => {}
                _ => continue,
            }
            let target = self.expand_redirect_target(redirect);
            // A plain file target (including the null device, which is a
            // real open(2) in GNU redir.c) is the only shape this walk
            // opens: closed forms (`&-`), fd dups (`&N`), /dev/fd aliases,
            // and process substitutions perform no filesystem open here.
            let plain_file_target = !is_closed_redirect_target(&target)
                && redirect_target_fd(&target).is_none()
                && crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_none()
                && !target.starts_with("<(")
                && !target.starts_with(">(");
            // rubash#2692 pregate tracking: a creation-kind probe on
            // a plain file target that does not exist yet will create
            // it; record the resolved path so the pregate caller can
            // undo the creation after a successful check (the
            // application walks for read/no-output builtins pass no
            // tracker and keep the side effect, which for them IS
            // the application). Net targets never create (their probe
            // is resolution-only, rubash#1967).
            // rubash#4325: an entry this walk's tracking just created
            // gets no probe verdict below — the pregate form undoes
            // its creations on success, so a later walk must re-run
            // the creating probe for it (the file has to exist when
            // the command ends).
            let mut created_here = false;
            if let Some(tracked) = created.as_deref_mut() {
                if plain_file_target
                    && !is_null_device(&target)
                    && matches!(
                        redirect.kind,
                        RedirectKind::Output
                            | RedirectKind::ClobberOutput
                            | RedirectKind::CombinedOutput
                            | RedirectKind::Append
                            | RedirectKind::CombinedAppend
                    )
                    && !crate::special_paths::is_net_redirect_target(&target)
                {
                    let output_target = self.redirect_output_path_target(&target);
                    let path = self.session_path(
                        self.redirect_target_filesystem_path_for(redirect, &output_target),
                    );
                    if !path.exists() {
                        created_here = true;
                        tracked.push(path);
                    }
                }
            }
            // rubash#2635: the probes below are GNU's redir_open (their
            // side effects stand); the dup2 onto a redirector at/above
            // the RLIMIT_NOFILE soft limit then fails EBADF naming the
            // redirector (redir.c r_output_direction /
            // r_input_direction). This walk serves the no-output
            // builtins (true / : / false), whose mirror applier below
            // keeps no fd >= 3 verdict of its own.
            // rubash#3818: /dev/null MUST still run the probe open
            // before the limit gate — under RLIMIT_NOFILE exhaustion
            // open("/dev/null") fails EMFILE ("/dev/null: Too many open
            // files") before dup2 is ever reached.
            let gate_fd = match redirect.kind {
                RedirectKind::Input | RedirectKind::ReadWrite => redirect.fd.unwrap_or(0),
                _ => redirect.fd.unwrap_or(1),
            };
            // rubash#4325: an earlier walk of this command already
            // probed this entry successfully — skip the probe battery
            // and go straight to the limit gate below. The recording
            // walk ran probe-then-gate in list order and a failed
            // walk aborts the dispatch before any later walk runs, so
            // the entry's verdict at its position is already settled;
            // re-running the gate keeps this walk's own ordering
            // honest at no syscall cost (the limit is the per-command
            // snapshot). An Opened verdict also counts as this walk's
            // own open for the mirror's opened_positions bookkeeping.
            let prior_verdict = self.redirect_probe_verdict(position, &target);
            if prior_verdict == Some(RedirectProbeVerdict::Opened) {
                if let Some(positions) = opened_positions.as_deref_mut() {
                    positions.insert(position);
                }
            }
            let mut probe_opened_file = false;
            let opened: Result<(), io::Error> = match prior_verdict {
                Some(_) => Ok(()),
                None => match redirect.kind {
                    RedirectKind::Output
                    | RedirectKind::ClobberOutput
                    | RedirectKind::CombinedOutput => {
                        if !plain_file_target {
                            continue;
                        }
                        // On a FIFO the create probe is a no-op whose
                        // open consumes the bind's rendezvous pairing
                        // (rubash#1820) — probe_output_redirect_file
                        // carves that out. The File-returning twin runs
                        // the same probe; Some(File) marks a plain
                        // filesystem target the probe really opened, so
                        // the mirror below skips its own re-open of this
                        // position (rubash#3828).
                        match crate::executor::shell_options::probe_output_redirect_file(
                            self,
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        ) {
                            Ok(Some(file)) => {
                                probe_opened_file = true;
                                if let Some(positions) = opened_positions.as_deref_mut() {
                                    positions.insert(position);
                                }
                                if retain_opened {
                                    self.retain_preopened_file(
                                        position,
                                        Some(redirect),
                                        &target,
                                        file,
                                    );
                                }
                                Ok(())
                            }
                            Ok(None) => Ok(()),
                            Err(error) => Err(error),
                        }
                    }
                    RedirectKind::Append | RedirectKind::CombinedAppend => {
                        if !plain_file_target {
                            continue;
                        }
                        // Same File-returning twin as the truncating arm
                        // above: Some(File) marks a plain filesystem
                        // target the probe really opened (rubash#3828).
                        match crate::executor::shell_options::probe_output_redirect_append_file(
                            self,
                            Some(redirect),
                            &target,
                        ) {
                            Ok(Some(file)) => {
                                probe_opened_file = true;
                                if let Some(positions) = opened_positions.as_deref_mut() {
                                    positions.insert(position);
                                }
                                if retain_opened {
                                    self.retain_preopened_file(
                                        position,
                                        Some(redirect),
                                        &target,
                                        file,
                                    );
                                }
                                Ok(())
                            }
                            Ok(None) => Ok(()),
                            Err(error) => Err(error),
                        }
                    }
                    RedirectKind::Input => {
                        if !plain_file_target {
                            continue;
                        }
                        // probe_input_redirect's errors already carry the
                        // `<target>: <strerror>` path_error shape.
                        self.probe_input_redirect(&target).map(|_| ())
                    }
                    RedirectKind::ReadWrite => {
                        if crate::special_paths::is_net_redirect_target(&target) {
                            // rubash#1967: the generic probe below opens
                            // the target as a filesystem path (with the
                            // create side effect on the mapped
                            // pseudo-path); a net target's setup question
                            // is resolution only — the funnel's bind
                            // (open_net_redirect) performs the one connect
                            // GNU's do_redirections performs.
                            self.validate_net_redirect_target(&target)
                                .map_err(|e| crate::posix_errors::path_error(&target, e))
                                .map(|_| ())
                        } else if !plain_file_target {
                            continue;
                        } else if self
                            .pending_preopened_redirects
                            .borrow()
                            .contains_key(&position)
                        {
                            // rubash#3828: the reject gate's `<>` open
                            // (open_readwrite_pair) already created the
                            // target and parked its handle — this probe
                            // would be the entry's SECOND open, which fails
                            // EACCES on a file created without owner-write
                            // (umask masking 0200). The open already
                            // happened; record the position so the mirror
                            // below skips its own re-probe too.
                            if let Some(positions) = opened_positions.as_deref_mut() {
                                positions.insert(position);
                            }
                            Ok(())
                        } else {
                            // rubash#3828: a plain filesystem target the
                            // probe really opened is recorded so the
                            // mirror below skips its own re-probe of this
                            // position; every other class (devices,
                            // synthetic /proc, fd aliases) keeps its own
                            // probe — the mirror's re-probe of those
                            // cannot fail EACCES on a created file.
                            match self.probe_input_redirect_readwrite(&target) {
                                Ok(file) => {
                                    if matches!(
                                        crate::special_paths::classify_special_path(&target),
                                        crate::special_paths::SpecialPathClass::Filesystem
                                    ) {
                                        probe_opened_file = true;
                                        if let Some(positions) = opened_positions.as_deref_mut() {
                                            positions.insert(position);
                                        }
                                        if retain_opened {
                                            self.retain_preopened_file(
                                                position, None, &target, file,
                                            );
                                        }
                                    }
                                    Ok(())
                                }
                                Err(error) => Err(crate::posix_errors::path_error(&target, error)),
                            }
                        }
                    }
                    _ => continue,
                },
            };
            if let Err(error) = opened {
                return Ok(Some(error));
            }
            // rubash#2635: see the gate note above — the probe open
            // succeeded (GNU's redir_open), so an over-limit
            // redirector now fails its dup2.
            if self.redirect_fd_over_limit(gate_fd) {
                return Ok(Some(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{gate_fd}: Bad file descriptor"),
                )));
            }
            // rubash#4325: probe and gate both passed at this entry's
            // list position — record the verdict so this command's
            // later walks skip the probe battery. Entries this walk
            // created keep no verdict (see created_here above).
            // ReadWrite entries are never recorded: their probe
            // carries positional bookkeeping the bind relies on —
            // the parked-handle path records the position in the
            // mirror walk's opened_positions (rubash#3828) — so a
            // verdict skip strands the bind without the handle the
            // probe parks: `umask 777; : <>f` failed EACCES when the
            // mirror walk skipped that probe and the bind's fresh
            // pair-open met the mode-000 file the first open created.
            // ReadWrite saves through the limit snapshot and the
            // anchor memo instead.
            if prior_verdict.is_none() && !created_here && redirect.kind != RedirectKind::ReadWrite
            {
                let verdict = if probe_opened_file {
                    RedirectProbeVerdict::Opened
                } else {
                    match redirect.kind {
                        // The mirror's input probes are positional
                        // (in-list bindings) — never verdict-skipped.
                        RedirectKind::Input => RedirectProbeVerdict::ProbedOther,
                        _ => match crate::special_paths::classify_special_path(&target) {
                            crate::special_paths::SpecialPathClass::NullDevice
                            | crate::special_paths::SpecialPathClass::ZeroDevice
                            | crate::special_paths::SpecialPathClass::RandomDevice
                            | crate::special_paths::SpecialPathClass::FullDevice
                            | crate::special_paths::SpecialPathClass::SyntheticProc => {
                                RedirectProbeVerdict::ProbedInert
                            }
                            _ => RedirectProbeVerdict::ProbedOther,
                        },
                    }
                };
                self.record_redirect_probe_verdict(position, &target, verdict);
            }
        }
        Ok(None)
    }
}

/// A redirect-only `exec` whose whole list is one truncating file
/// output binds what the gate opened
/// (execute_stdio_only_exec_redirect_inner). Longer lists do not: a
/// parked descriptor would stay open while the walk applies the entries
/// before it, which may close or replace that very number. An append
/// keeps its own open in the walk, so it must not meet a file the gate
/// created (umask may have left it without owner write).
fn exec_adopts_open(cmd: &CommandNode) -> bool {
    use crate::parser::RedirectKind;
    matches!(
        cmd.redirects.as_slice(),
        [redirect] if matches!(
            redirect.kind,
            RedirectKind::Output | RedirectKind::ClobberOutput | RedirectKind::CombinedOutput
        )
    ) && crate::executor::trap_exec::exec_has_only_redirects(cmd)
}
