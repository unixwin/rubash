use super::*;

impl Executor {
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read_input_for_command_inner(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        silent: bool,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        // rubash#1250: hold untrapped SIGINT at the mailbox handler for
        // the whole acquisition, like the `sleep` fast path: an
        // interactive `read -t 30` (or a plain tty read) otherwise sat
        // in its blocking read while Ctrl-C waited for a command
        // boundary that could never arrive. The blocking loops below
        // poll take_read_sigint_abort in slices and abandon the read
        // with status 128+SIGINT, assigning nothing.
        #[cfg(unix)]
        let _sigint_guard =
            super::external_inner::ForegroundBuiltinSigintGuard::hold_if_interactive_untrapped(
                self,
            );
        #[cfg(unix)]
        {
            self.read_sigint_guard_armed = _sigint_guard.is_armed();
        }
        // An interrupt consumed by an earlier transport in this same
        // acquisition ends it: no second transport may block again.
        if self.read_interrupted_signal.is_some() {
            return None;
        }
        // read.def:949 eof bookkeeping: each fresh record read starts with
        // the delimiter unsatisfied; the leaf readers below set the flag
        // when they exhaust their input before finding it.
        self.read_eof_no_delimiter = false;
        self.fd_table.read_eof_no_delimiter = false;
        // niubash#684: same reset discipline for the process-stdin EOF
        // verdict — it describes THIS acquisition only.
        self.read_process_stdin_eof = false;
        self.fd_table.read_error = None;
        // read.def check_read_timeout runs at the top of every read-loop
        // iteration — including before the first byte — so a deadline that
        // already expired during setup reports timeout even on buffered
        // input (e.g. `read -t .001 a <<<abcde`, whose GNU pipe herestring
        // is not S_ISREG and keeps the timeout armed).
        if let Some(deadline) = self.read_deadline {
            if std::time::Instant::now() >= deadline {
                self.read_timed_out = true;
                return None;
            }
        }
        // rubash#721: `< /dev/fd/N` with N closed is an open failure, not an
        // empty input. GNU opens the alias through the kernel and reports
        // ENOENT (`read -r z < /dev/fd/6` -> "/dev/fd/6: No such file or
        // directory", rc 1). The alias branch below stages an empty mirror,
        // which made `read` see plain EOF and return 1 with no diagnostic.
        // rubash#2329: "closed" is judged at the spelling's own list
        // position (redir.c:237 do_redirections): an entry earlier in
        // THIS command's list may bind the source (a plain file, a
        // materialized endpoint, or a chain ending at an ambient fd),
        // and that binding — not the ambient table — decides whether
        // the open dangles.
        if read_fd.is_none() {
            for (position, redirect) in cmd.redirects.iter().enumerate() {
                if redirect.kind != crate::parser::RedirectKind::Input
                    || redirect.fd.unwrap_or(0) != 0
                    || redirect.fd_var.is_some()
                {
                    continue;
                }
                let Some(source) = super::execution_misc::dev_stdio_redirect_fd(&redirect.target)
                else {
                    continue;
                };
                use crate::executor::external_setup::InListBinding;
                let source_open = match self.in_list_binding(cmd, position, source) {
                    InListBinding::File(_) | InListBinding::Other => true,
                    InListBinding::AmbientOf(ambient_fd) => super::redirection::dup_source_fd_open(
                        &self.fd_table,
                        ambient_fd,
                        &std::collections::HashMap::new(),
                    ),
                    InListBinding::Closed => false,
                    InListBinding::NotBound => super::redirection::dup_source_fd_open(
                        &self.fd_table,
                        source,
                        &std::collections::HashMap::new(),
                    ),
                };
                if !source_open {
                    let mut stderr = Vec::new();
                    let _ = writeln!(
                        &mut stderr,
                        "{}{}: No such file or directory",
                        self.error_prefix(),
                        redirect.target
                    );
                    let _ = self.write_redirected_command_stderr(cmd, &stderr);
                    return None;
                }
            }
        }
        // rubash#3774: the command's OWN redirect list may leave the
        // read descriptor write-only (`read x 0>out2.txt`,
        // `read -u 3 x 3>file`). GNU applies the list before the
        // builtin runs (redir.c:237 do_redirections), so the
        // descriptor IS open — sh_validfd passes — and the read
        // itself fails EBADF (read.def:911). execute_read never binds
        // the own list into the fd table (builtin_redirects.rs), so
        // the ambient entry still shows the readable process stdin
        // and every transport below reads it to a silent EOF. Judge
        // the list's winner here, before any serve: an output-class
        // winner records the hard read error the builtin renders,
        // and no transport runs.
        if self.own_list_leaves_fd_write_only(cmd, read_fd.unwrap_or(0), cmd.redirects.len()) {
            if self.fd_table.read_error.is_none() {
                self.fd_table.read_error = Some("Bad file descriptor".to_string());
            }
            return None;
        }
        // rubash#2339: `read -e`/`-E` with a terminal behind the read
        // descriptor acquires through the line editor instead of the
        // raw scanner (read.def:685-710 edit_line). The gate inside
        // decides; on any non-terminal shape it declines and the
        // transports below run untouched (read.def:489-497 clears
        // edit/prompt/initial-text for non-tty input).
        if self.read_edit_armed {
            if let Some(result) =
                self.try_read_with_line_editor(cmd, read_fd, silent, delimiter, char_limit)
            {
                return result;
            }
        }
        // An unnumbered heredoc is the last stdin redirect, so it overrides
        // an earlier `<&fd`. An explicit `read -u N` still owns the input fd.
        if read_fd.is_none() {
            if cmd.heredoc_body.is_some() {
                let input = self.expand_heredoc_body_mut_from_carrier(&cmd.heredoc_body);
                let (record, eof_no_delimiter) = slurped_record(
                    input,
                    delimiter,
                    self.read_delim_word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
                self.read_eof_no_delimiter |= eof_no_delimiter;
                return Some(record);
            }
            if let Some(heredoc) = &cmd.heredoc {
                let input = self.expand_heredoc_body_mut(heredoc);
                let (record, eof_no_delimiter) = slurped_record(
                    input,
                    delimiter,
                    self.read_delim_word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
                self.read_eof_no_delimiter |= eof_no_delimiter;
                return Some(record);
            }
        }

        // GNU read.def `-u N` selects the descriptor builtin_read zreads;
        // `-u 0` names fd 0 itself, so it is the ordinary fd-0 read below,
        // not a numbered-fd serve — the fd-table-only transports would
        // report EOF where a pipeline stage parks its input on the
        // FUNCTION_STDIN mirror (rubash#938).
        if let Some(fd) = read_fd.filter(|fd| *fd != 0) {
            // rubash#2305: the command's OWN redirect list is
            // authoritative for the descriptor — GNU applies it over
            // the ambient state before the builtin runs (redir.c:237
            // do_redirections). A heredoc or dup own binding therefore
            // serves BEFORE the ambient transports below; the historic
            // per-kind order (own file, coproc, ambient table entry,
            // own heredoc as a last resort) let an ambient entry
            // shadow the effective own binding, and a self-dup is
            // GNU's no-op (redir.c:1128 `redir_fd != redirector`), so
            // it keeps the ambient serve.
            match self.own_input_binding_scan(cmd, fd, None) {
                Some((_position, super::read_redirected_fd::OwnInputBinding::Heredoc)) => {
                    return self.read_heredoc_fd_input(
                        cmd,
                        fd,
                        delimiter,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    );
                }
                Some((
                    dup_position,
                    super::read_redirected_fd::OwnInputBinding::Duplicate(source),
                )) if source != fd => {
                    return self.read_dup_fd_input(
                        cmd,
                        source,
                        dup_position,
                        delimiter,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    );
                }
                Some((_position, super::read_redirected_fd::OwnInputBinding::Close)) => {
                    return None
                }
                _ => {}
            }
            if let Some(line) = self.read_redirected_fd(
                cmd,
                fd,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            ) {
                return Some(line);
            }
            if let Some(output) = self.read_coproc_stdout(
                fd,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            ) {
                // read.def:949 EOF accounting is owned by
                // read_coproc_stdout itself: it sets read_eof_no_delimiter
                // only when the pipe ended before the delimiter arrived.
                // Re-deriving EOF here from the TRIMMED record inverted
                // every success case — trim_read_input has already removed
                // the delimiter, so a full line (or a -n/-N limit stop)
                // always looked like EOF (rubash#1623).
                return Some(trim_read_input(
                    output,
                    delimiter,
                    self.read_delim_word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                ));
            }
            // A dup of fd 0 (`exec 8<&0; read -u 8`) shares fd 0's open file
            // description (redir.c dup via fd_table dup_entry), so once the
            // descriptor reads as the inherited process stdin it is served
            // from the SAME transports as an fd 0 read — GNU builtin_read
            // reads one descriptor and the `-u N` shape must not be a weaker
            // read than `read` (niubash#279: the inherited-stdin endpoint
            // returned None here and the console keystroke never reached
            // any reader).
            if fd != 0
                && matches!(
                    self.fd_table.read_endpoint(fd),
                    Some(FdReadEndpoint::InheritedProcessStdin)
                )
            {
                return self.read_dup_of_stdin(
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
            }
            // rubash#3999: `fd` may name an undo save an earlier
            // entry earned — a live descriptor GNU's walk holds at
            // end of list but the fd table cannot see
            // (add_undo_redirect, redir.c:1296). Resolve it through
            // the same walk space (fd_walk_register_saves) before
            // the ambient transports.
            if let Some(line) = self.read_walk_bound_fd_input(
                cmd,
                fd,
                cmd.redirects.len(),
                silent,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            ) {
                return Some(line);
            }
            return self
                .read_virtual_fd_stdin(
                    fd,
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                )
                .or_else(|| {
                    self.read_heredoc_fd_input(
                        cmd,
                        fd,
                        delimiter,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    )
                });
        }

        // GNU redir.c:1128 do_redirection_internal gates a descriptor
        // dup's whole action — the dup2 AND the r_move_input close — on
        // `redir_fd != redirector`: `read x <&0`, `read x <&0-`,
        // `read x </dev/stdin` and the `/dev/fd/0` / `/proc/self/fd/0`
        // aliases all leave fd 0 bound exactly as it was. The builtin
        // must therefore read the ordinary fd-0 transports below like a
        // bare `read`; the descriptor serve only consults the fd table
        // and reports EOF where the pipeline stage's FUNCTION_STDIN
        // mirror holds the pipe data (rubash#938).
        // GNU redir.c: last fd-0 redirect wins (rubash#1391). If the last
        // stdin redirect is a herestring, the file-redirect path below must
        // be skipped even when cmd.redirect_in is set.
        let last_stdin_is_herestring = cmd
            .redirects
            .iter()
            .rev()
            .find(|r| {
                r.fd.unwrap_or(0) == 0
                    && matches!(
                        r.kind,
                        crate::parser::RedirectKind::Input
                            | crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                            | crate::parser::RedirectKind::DuplicateInput
                            | crate::parser::RedirectKind::CloseInput
                    )
            })
            .is_some_and(|r| matches!(r.kind, crate::parser::RedirectKind::HereString));
        let fd0_self_dup = cmd.redirect_in.as_deref().is_some_and(|redirect| {
            redirect.fd_var.is_none()
                && redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect_target_fd_and_move(&self.expand_redirect_target(redirect)),
                    Some((0, _))
                )
        });
        if let Some(redirect) = cmd
            .redirect_in
            .as_deref()
            .filter(|_| !fd0_self_dup && !last_stdin_is_herestring)
        {
            if redirect.fd.unwrap_or(0) != 0 {
                return None;
            }
            if is_closed_redirect_target(&self.expand_redirect_target(redirect)) {
                return None;
            }
            if let Some(source) = redirect
                .target
                .strip_prefix("<(")
                .and_then(|target| target.strip_suffix(')'))
            {
                // rubash#1952: stream first — serve the record from the
                // spawned body's live pipe through a scratch fd (GNU
                // subst.c:6362 process_substitute forks the body; the
                // record reader observes real arrival). The timed
                // collection below is the spawn-failure fallback.
                if let Some(fd) = self.allocate_dynamic_fd() {
                    if let Some(file_fd) = self.spawn_input_process_substitution_child(
                        source,
                        super::command_text::procsub_body_seed_line(cmd, self.ambient_line.get()),
                        &[],
                        0,
                        None,
                    ) {
                        self.fd_table
                            .open_input(fd, FdReadEndpoint::File(file_fd), true);
                        let line = self.fd_table.read_text(
                            fd,
                            delimiter,
                            char_limit,
                            exact_char_limit,
                            escape_aware,
                            raw,
                        );
                        self.fd_table.entries.remove(&fd);
                        return Some(match line {
                            Some(line) => trim_read_input(
                                line,
                                delimiter,
                                self.read_delim_word_byte,
                                char_limit,
                                exact_char_limit,
                                escape_aware,
                                raw,
                            ),
                            None => {
                                if !self.fd_table.read_timed_out {
                                    self.read_eof_no_delimiter = true;
                                }
                                String::new()
                            }
                        });
                    }
                }
                if let Some((output, body_timing)) =
                    self.process_substitution_output_bytes_timed(source)
                {
                    // rubash#1141: serve the record through a scratch
                    // fd-table endpoint so the substitution body's
                    // production schedule judges it like any other
                    // materialized stream (fd_table::read_bytes).
                    if let Some(fd) = self.allocate_dynamic_fd() {
                        self.fd_table.open_input(
                            fd,
                            FdReadEndpoint::process_substitution_bytes(output),
                            true,
                        );
                        if let Some(timing) = body_timing {
                            self.fd_table.set_input_timing(fd, timing);
                        }
                        let line = self.fd_table.read_text(
                            fd,
                            delimiter,
                            char_limit,
                            exact_char_limit,
                            escape_aware,
                            raw,
                        );
                        self.fd_table.entries.remove(&fd);
                        return Some(match line {
                            Some(line) => trim_read_input(
                                line,
                                delimiter,
                                self.read_delim_word_byte,
                                char_limit,
                                exact_char_limit,
                                escape_aware,
                                raw,
                            ),
                            None => {
                                if !self.fd_table.read_timed_out {
                                    self.read_eof_no_delimiter = true;
                                }
                                String::new()
                            }
                        });
                    }
                    let output = bytes_to_shell_text(&output);
                    // e3 (niubash#536) accounting: the pre-e3 formula
                    // `!record_contains_delimiter(..)` misreports EOF when
                    // a -n/-N limit stopped the trim before the end of the
                    // slurped text; replay the per-unit walk instead.
                    let (record, eof_no_delimiter) = slurped_record(
                        output,
                        delimiter,
                        self.read_delim_word_byte,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    );
                    self.read_eof_no_delimiter |= eof_no_delimiter;
                    return Some(record);
                }
            }

            let expanded_target = self.expand_redirect_target(redirect);
            // `<&N`, the move form `<&N-` (make_cmd.c:704-718), and the
            // fd-alias paths (`/dev/stdin`, `/dev/fd/N`, `/proc/self/fd/N`)
            // all name a descriptor. GNU redir.c opens the alias device
            // file, which the kernel resolves to a dup of fd N — reading it
            // reads that descriptor (redir.c:1153). Windows has no such
            // filesystem (shell_path_to_windows maps `/dev/stdin` to CONIN$,
            // so the builtin blocked on the console instead of the piped
            // fd 0: niubash#700; `/dev/fd/N` opened a nonexistent path and
            // read empty: niubash#701). Resolve the alias to its descriptor
            // here and serve it through the same fd-table/dup machinery as
            // `<&N`.
            if let Some((fd, _move_fd)) = redirect_target_fd_and_move(&expanded_target) {
                // rubash#2256 (wave 2): the serves below model a DUP
                // (the `<&N` word: the consumer shares fd N's stream).
                // A path SPELLING (`< /dev/fd/N`, kind Input) is an
                // open() instead: for a regular-file source the
                // resolver's fresh open reads from offset 0 and
                // leaves fd N's own offset unmoved, so repeated
                // `read x < /dev/fd/6` re-reads the first record
                // instead of walking the shared offset.
                if !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput) {
                    // rubash#2329: the spelling resolves against the
                    // descriptor as bound at THIS entry's position in
                    // the command's own list (redir.c:237
                    // do_redirections; the RF_DEVFD open, redir.c:603):
                    // an in-list plain-file binding reopens THAT file
                    // fresh — the ambient judgments below must not
                    // speak for it (an ambient socket on the same
                    // number is a different binding) — and a dup chain
                    // ending at an ambient fd judges that fd instead.
                    let position = cmd
                        .redirects
                        .iter()
                        .rposition(|entry| {
                            entry.fd.unwrap_or(0) == redirect.fd.unwrap_or(0)
                                && entry.kind == redirect.kind
                                && self.expand_redirect_target(entry) == expanded_target
                        })
                        .unwrap_or(cmd.redirects.len());
                    use crate::executor::external_setup::InListBinding;
                    let (judged_fd, in_list_path) = match self.in_list_binding(cmd, position, fd) {
                        InListBinding::File(path) => (fd, Some(path)),
                        InListBinding::AmbientOf(ambient_fd) => (ambient_fd, None),
                        InListBinding::Other | InListBinding::Closed | InListBinding::NotBound => {
                            (fd, None)
                        }
                    };
                    // rubash#2276: a socket endpoint's spelling-open
                    // fails ENXIO in GNU — decline the serve (the
                    // read reports no input, its failure shape; the
                    // dup machinery below is the `<&N` descriptor
                    // face and must keep streaming sockets).
                    if in_list_path.is_none()
                        && self.fd_alias_spelling_open_error(judged_fd).is_some()
                    {
                        return None;
                    }
                    if let Some(path) =
                        in_list_path.or_else(|| self.fd_alias_reopen_path(judged_fd))
                    {
                        if let Ok(fresh) = FileFd::open_read(path) {
                            if let Some(scratch) = self.allocate_dynamic_fd() {
                                self.fd_table.open_input(
                                    scratch,
                                    FdReadEndpoint::File(fresh),
                                    true,
                                );
                                let line = self.fd_table.read_text(
                                    scratch,
                                    delimiter,
                                    char_limit,
                                    exact_char_limit,
                                    escape_aware,
                                    raw,
                                );
                                self.fd_table.entries.remove(&scratch);
                                return Some(match line {
                                    Some(line) => trim_read_input(
                                        line,
                                        delimiter,
                                        self.read_delim_word_byte,
                                        char_limit,
                                        exact_char_limit,
                                        escape_aware,
                                        raw,
                                    ),
                                    None => {
                                        if !self.fd_table.read_timed_out {
                                            self.read_eof_no_delimiter = true;
                                        }
                                        String::new()
                                    }
                                });
                            }
                        }
                    }
                }
                // `<&8` after `exec 8<&0` — a dup of the process stdin
                // reads from the same transports as fd 0 itself
                // (niubash#279: the console keystroke must reach the
                // dup descriptor's reader, not collapse to EOF).
                if fd != 0
                    && matches!(
                        self.fd_table.read_endpoint(fd),
                        Some(FdReadEndpoint::InheritedProcessStdin)
                    )
                {
                    return self.read_dup_of_stdin(
                        silent,
                        delimiter,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    );
                }
                if let Some(output) = self.read_coproc_stdout(
                    fd,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                ) {
                    return Some(output);
                }
                // rubash#3999: `fd` may name an undo save an earlier
                // entry earned — a live descriptor GNU's walk holds
                // at this dup's position but the fd table cannot see
                // (add_undo_redirect, redir.c:1296). Resolve it
                // through the same walk space (fd_walk_register_saves)
                // before the ambient transports.
                if let Some(line) = self.read_walk_bound_fd_input(
                    cmd,
                    fd,
                    self.redirect_list_position(cmd, redirect),
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                ) {
                    return Some(line);
                }
                if let Some(line) = self.read_virtual_fd_stdin(
                    fd,
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                ) {
                    return Some(line);
                }
                return self.read_heredoc_fd_input(
                    cmd,
                    fd,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
            }

            // rubash#1917/#1900: synthetic /proc targets are judged by
            // the registry on their SHELL spelling, before any path
            // translation. The translated path's metadata never exists
            // for them on Windows, so the gate below misrouted them
            // into the device branch and the read failed (or read
            // empty) — the same ladder-skip family as rubash#1904's
            // $(<file) face. Content slurps here, exactly as the serve
            // further down does; a link resolves to its native target
            // and continues through the ordinary file flow with it
            // (the session cwd answers for self/cwd, per G-02).
            if let Some(bytes) = crate::special_paths::synthetic_proc_content(&expanded_target) {
                let input = crate::executor::substitution_metadata::bytes_to_shell_text(&bytes);
                if input.is_empty() {
                    return None;
                }
                let (record, eof_no_delimiter) = slurped_record(
                    input,
                    delimiter,
                    self.read_delim_word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
                self.read_eof_no_delimiter |= eof_no_delimiter;
                return Some(record);
            }
            // rubash#2091: a /dev/tcp|udp target is judged by the
            // registry on its shell spelling too — it has no filesystem
            // path at all, so the translated-path machinery below
            // served a silent EOF and the connection GNU's
            // do_redirections performs (redir.c netopen) never
            // happened, for `<>` and plain `<` alike. Connect once here
            // and serve the record off the live socket, bound
            // transiently as fd 0 like the device branch below; a
            // failed connect is the redirection's failure, reported in
            // the serve like the dangling-alias face above
            // (rubash#721).
            if crate::special_paths::is_net_redirect_target(&expanded_target) {
                // rubash#2124: the simple-command funnel's bind may
                // already have connected this command's winning net
                // input and bound it on fd 0 — serve the bound
                // endpoint instead of connecting a second time. The
                // serve result is authoritative: the endpoint IS this
                // target's stream, so its EOF is the read's EOF.
                if self.dispatch_net_bound_fds.contains(&0) {
                    return self.read_virtual_fd_stdin(
                        0,
                        silent,
                        delimiter,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    );
                }
                match self.open_net_redirect(&expanded_target) {
                    Ok(file) => {
                        let file = FileFd::from_redirect_file(file, expanded_target.clone().into());
                        // rubash#3728: snapshot fd 0 with a kernel dup
                        // (saved_entry), not a bare Rc clone — the bind
                        // below retires the displaced descriptor
                        // (rubash#3213), so a cloned save would restore
                        // a dead entry (same hazard as #3706). A dup
                        // failure fails this read (GNU REDIRECTION_ERROR
                        // on a failed F_DUPFD save, redir.c:965).
                        let saved = match self.fd_table.saved_entry(0) {
                            Ok(saved) => saved,
                            Err(_) => return None,
                        };
                        self.fd_table
                            .open_input(0, FdReadEndpoint::File(file), false);
                        let line = self.read_virtual_fd_stdin(
                            0,
                            silent,
                            delimiter,
                            char_limit,
                            exact_char_limit,
                            escape_aware,
                            raw,
                        );
                        match saved {
                            Some(entry) => {
                                self.fd_table.entries.insert(0, entry);
                            }
                            None => {
                                self.fd_table.entries.remove(&0);
                            }
                        }
                        return line;
                    }
                    Err(error) => {
                        let mut stderr = Vec::new();
                        let _ = writeln!(
                            &mut stderr,
                            "{}{}",
                            self.error_prefix(),
                            crate::posix_errors::message(&error)
                        );
                        let _ = self.write_redirected_command_stderr(cmd, &stderr);
                        return None;
                    }
                }
            }
            let link_native = {
                let (cwd_forms, root_forms) = self.proc_link_forms();
                crate::special_paths::synthetic_link_target(
                    &expanded_target,
                    Some(&cwd_forms),
                    Some(&root_forms),
                )
            }
            .map(|link| link.native);

            // niubash#177: same operand resolution as open_input_redirect —
            // a virtual-root input operand may exist only under its `.exe`
            // spelling on disk.
            let path = match &link_native {
                Some(native) => std::path::PathBuf::from(native),
                None => self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&expanded_target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                )),
            };
            // rubash#3268: from a deleted cwd the joined spelling's
            // metadata and opens below die at the dead component —
            // when the cwd anchor applies for the relative operand,
            // the anchor's fstatat supplies the is-file classification
            // and its openat the handle, so the transient-bind and
            // slurp arms run exactly as on a live cwd. (The rejection
            // gates own the missing-target diagnostic; a failed
            // anchored open keeps this funnel's plain decline.)
            #[cfg(unix)]
            let anchored_operand = if expanded_target.is_empty() {
                None
            } else {
                let fs_operand = self.redirect_target_filesystem_path(&expanded_target);
                if fs_operand.is_relative() && self.fstatat_via_cwd_anchor(&fs_operand).is_some() {
                    Some(fs_operand)
                } else {
                    None
                }
            };
            #[cfg(not(unix))]
            let anchored_operand: Option<std::path::PathBuf> = None;
            #[cfg(unix)]
            // clippy::useless_conversion: the widenings are load-bearing
            // on bionic/darwin where the raw types are narrower than u32.
            #[allow(clippy::useless_conversion)]
            let anchored_is_file = anchored_operand.as_ref().is_some_and(|operand| {
                matches!(
                    self.fstatat_via_cwd_anchor(operand),
                    Some(Ok(stat)) if (u32::from(stat.st_mode) & u32::from(libc::S_IFMT))
                        == u32::from(libc::S_IFREG)
                )
            });
            #[cfg(not(unix))]
            let anchored_is_file = false;
            if redirect.append {
                let _ = OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(&path);
            }
            // rubash#1903: a WinuxCmd fifo marker is a regular file on
            // disk, so the live-handle branch below would bind the
            // marker file itself and the slurp further down would read
            // its bytes. Bind the rendezvous read handle transiently
            // instead — the same record-wise live read, over the pipe.
            #[cfg(windows)]
            if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&path) {
                let Ok(server) = crate::winuxcmd_fifo::open_winuxcmd_fifo_read(&path, &|| {
                    crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
                }) else {
                    return None;
                };
                let file = FileFd::from_file(server, path.clone());
                // rubash#3728: kernel-dup snapshot of fd 0 (see the
                // /dev/tcp arm above) — the bind below retires the
                // displaced descriptor (rubash#3213).
                let saved = match self.fd_table.saved_entry(0) {
                    Ok(saved) => saved,
                    Err(_) => return None,
                };
                self.fd_table
                    .open_input(0, FdReadEndpoint::File(file), false);
                let line = self.read_virtual_fd_stdin(
                    0,
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
                match saved {
                    Some(entry) => {
                        self.fd_table.entries.insert(0, entry);
                    }
                    None => {
                        self.fd_table.entries.remove(&0);
                    }
                }
                return line;
            }
            // GNU redir.c opens the target as the command's fd 0; for
            // non-regular inputs (/dev/tty → CON, NUL, a fifo) the read must
            // come byte-wise off the live handle — a slurp-to-EOF would
            // block forever on a device and `read -t` needs the bounded
            // wait. Bind it transiently so fd_table's deadline-aware record
            // reader handles the stream.
            if !std::fs::metadata(&path)
                .map(|m| m.is_file())
                .unwrap_or(anchored_is_file)
            {
                let Ok(file) = FileFd::open_read(path.clone()).map_err(|error| {
                    // rubash#3268: the plain open died with the joined
                    // spelling — when the anchor applies, its openat
                    // is the bind's one open.
                    #[cfg(unix)]
                    {
                        match &anchored_operand {
                            Some(operand) => self
                                .open_via_cwd_anchor(operand, libc::O_RDONLY, 0)
                                .and_then(|result| result.ok())
                                .map(|file| FileFd::from_file(file, path.clone()))
                                .ok_or(error),
                            None => Err(error),
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = &anchored_operand;
                        error
                    }
                }) else {
                    return None;
                };
                // rubash#3728: kernel-dup snapshot of fd 0 (see the
                // /dev/tcp arm above) — the bind below retires the
                // displaced descriptor (rubash#3213).
                let saved = match self.fd_table.saved_entry(0) {
                    Ok(saved) => saved,
                    Err(_) => return None,
                };
                self.fd_table
                    .open_input(0, FdReadEndpoint::File(file), false);
                let line = self.read_virtual_fd_stdin(
                    0,
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
                match saved {
                    Some(entry) => {
                        self.fd_table.entries.insert(0, entry);
                    }
                    None => {
                        self.fd_table.entries.remove(&0);
                    }
                }
                return line;
            }
            // rubash#1141: a timed process-substitution stream is served
            // through a scratch fd-table endpoint so the body's
            // production schedule judges the record (fd_table::read_bytes)
            // — the plain text serve below would hand the consumer bytes
            // that, on GNU's pipe, had not arrived by the deadline. The
            // take drains the stream exactly like the text serve does.
            let procsub_taken = self.procsub_stream_take_timed(&path);
            if let Some((bytes, Some(timing), base)) = &procsub_taken {
                if let Some(shifted) = timing.borrow().shifted(*base) {
                    if let Some(fd) = self.allocate_dynamic_fd() {
                        self.fd_table.open_input(
                            fd,
                            FdReadEndpoint::process_substitution_bytes(bytes.clone()),
                            true,
                        );
                        self.fd_table.set_input_timing(fd, shifted.shared());
                        let line = self.fd_table.read_text(
                            fd,
                            delimiter,
                            char_limit,
                            exact_char_limit,
                            escape_aware,
                            raw,
                        );
                        self.fd_table.entries.remove(&fd);
                        return Some(match line {
                            Some(line) => trim_read_input(
                                line,
                                delimiter,
                                self.read_delim_word_byte,
                                char_limit,
                                exact_char_limit,
                                escape_aware,
                                raw,
                            ),
                            None => {
                                if !self.fd_table.read_timed_out {
                                    self.read_eof_no_delimiter = true;
                                }
                                String::new()
                            }
                        });
                    }
                }
            }
            // GNU read receives raw bytes from redir.c-opened inputs. Keep
            // invalid UTF-8 inside the RAW_BYTE_MARKER carrier instead of
            // dropping the whole record at this boundary.
            // rubash#1937: a synthetic-link target resolving to a
            // directory (/proc/self/cwd) — GNU's read fails EISDIR on
            // the descriptor itself (read.def:911). Record the read
            // error so the builtin renders
            // `read: 0: read error: Is a directory` instead of serving
            // the mapped literal path's unrelated failure. The facts
            // are a stub off Windows, where the real directory read
            // below produces the same failure natively.
            if crate::proc_vfs::proc_unary_facts(&expanded_target)
                .is_some_and(|facts| facts.is_link && facts.link_target_is_dir)
            {
                self.fd_table.read_error = Some("Is a directory".to_string());
                return None;
            }
            // Perf (read dossier H2): a plain regular file is served
            // through the same transient fd-0 bind as the device branch
            // above, so the fd table's seekable reader
            // (read_file_bytes_buffered: chunked read, scan to the
            // delimiter, rewind) consumes only the record. GNU does
            // exactly this for a regular file (read.def:662-668 leaves
            // unbuffered_read == 0 for non-tty, non-pipe input;
            // read.def:738 zreadc fills a 4096-byte buffer,
            // zread.c:41 ZBUFSIZ;
            // read.def:939-940 zsyncfd rewinds). The slurp below read
            // the WHOLE file into a String (plus a 16-byte-per-character
            // index Vec) to serve one record: `read -r first < 20MB.log`
            // took 0.28 s and 372 MB RSS where GNU takes 3 ms / 11 MB.
            // Synthetic /proc content and draining procsub carriers keep
            // the slurp: they are not files the descriptor can rewind.
            if procsub_taken.is_none()
                && crate::special_paths::synthetic_proc_content(&expanded_target).is_none()
            {
                let opened = FileFd::open_read(path.clone()).ok();
                #[cfg(unix)]
                let opened = opened.or_else(|| {
                    anchored_operand.as_ref().and_then(|operand| {
                        self.open_via_cwd_anchor(operand, libc::O_RDONLY, 0)
                            .and_then(|result| result.ok())
                            .map(|file| FileFd::from_file(file, path.clone()))
                    })
                });
                if let Some(file) = opened {
                    // rubash#3728: kernel-dup snapshot of fd 0, exactly
                    // as the device branch above takes it.
                    let saved = match self.fd_table.saved_entry(0) {
                        Ok(saved) => saved,
                        Err(_) => return None,
                    };
                    self.fd_table
                        .open_input(0, FdReadEndpoint::File(file), false);
                    let line = self.read_virtual_fd_stdin(
                        0,
                        silent,
                        delimiter,
                        char_limit,
                        exact_char_limit,
                        escape_aware,
                        raw,
                    );
                    match saved {
                        Some(entry) => {
                            self.fd_table.entries.insert(0, entry);
                        }
                        None => {
                            self.fd_table.entries.remove(&0);
                        }
                    }
                    return line;
                }
                // An open failure falls through to the slurp, which
                // owns the historical failure shapes (rubash#3268).
            }
            // Q11 /proc P1: synthetic files are served before the filesystem
            // (docs/proc-vfs-plan.md hook B).
            let input = if let Some(bytes) =
                crate::special_paths::synthetic_proc_content(&expanded_target)
            {
                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes)
            } else if let Some((bytes, _, _)) = procsub_taken {
                // `<(cmd)` carrier path: the word names a draining
                // stream — serve the shared remainder (subst.c:7143).
                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes)
            } else {
                match crate::executor::substitution_metadata::read_shell_input_file(&path) {
                    Ok(text) => text,
                    Err(_) => {
                        // rubash#3268: the plain read died with the
                        // joined spelling — the anchored read face
                        // (read_session_anchored, the emulated-cat
                        // ladder) serves the bytes when the anchor
                        // applies; any other failure keeps the plain
                        // decline.
                        #[cfg(not(unix))]
                        return None;
                        #[cfg(unix)]
                        anchored_operand.as_ref().and_then(|operand| {
                            self.read_session_anchored(operand, &path)
                                .ok()
                                .map(|bytes| {
                                    crate::executor::substitution_metadata::bytes_to_shell_text(
                                        &bytes,
                                    )
                                })
                        })?
                    }
                }
            };
            if input.is_empty() {
                return None;
            }
            let (record, eof_no_delimiter) = slurped_record(
                input,
                delimiter,
                self.read_delim_word_byte,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            );
            self.read_eof_no_delimiter |= eof_no_delimiter;
            return Some(record);
        }

        // Here-strings are command-local input. Persistent virtual fds must
        // bypass `stdin_string_for_command`, whose legacy remaining-text view
        // does not advance the shared fd cursor.
        // rubash#1966: the body may live in EITHER store — the parser
        // places an unnumbered `<<<` in cmd.here_string but a numbered
        // `0<<<` (and `0<<`) in heredoc_redirects with fd == Some(0)
        // (parser/redirections.rs assign_here_string_redirect_raw).
        // stdin_string_for_command_mut resolves both stores (its
        // fd-0-winner logic owns the ordering); this funnel's admission
        // check looked only at the unnumbered field, so a numbered
        // here-string was invisible to `read` and the builtin fell
        // through to the process stdin (EOF / a block) instead.
        let has_fd0_body = cmd.here_string.is_some()
            || cmd
                .heredoc_redirects
                .iter()
                .any(|redirect| redirect.fd == Some(0));
        if has_fd0_body {
            if let Some(line) = self.stdin_string_for_command_mut(cmd) {
                let (record, eof_no_delimiter) = slurped_record(
                    line,
                    delimiter,
                    self.read_delim_word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                );
                self.read_eof_no_delimiter |= eof_no_delimiter;
                return Some(record);
            }
        }

        // Persistent fd 0 owns the shared cursor. The legacy mirror can be
        // present for external setup, but must not reset a shell read to offset 0.
        // A File, Text (heredoc/here-string), or ProcessSubstitution binding
        // from an explicit stdin redirection is a real open file description
        // (`done < file` / `exec 0<file` / `{ ...; } 0<<<str` / `0< <(cmd)`):
        // GNU builtin_read reads one descriptor (read.def:294), so EOF on that
        // endpoint is final — falling through to the FUNCTION_STDIN mirror
        // would serve the enclosing pipeline stage's stdin as a trailing record
        // and leave that mirror consumed (niubash#276: `while read; done < f`
        // then `read` saw a false EOF).
        // EXCEPTION — the null device on fd 0 is not a user binding: async
        // materialization parks the /dev/null default there, and the staged
        // FUNCTION_STDIN mirror IS the compound's own input in that state
        // (redir.tests redir5-adjacent heredoc loop: EOF on NUL must fall
        // through to the mirror or the loop's first read reports EOF and
        // never runs). NUL carries no records, so this cannot reintroduce
        // the #276 contamination — there is no file record to steal.
        let fd0_file_is_null = match self.fd_table.read_endpoint(0) {
            Some(FdReadEndpoint::File(ref file)) => {
                crate::executor::is_null_device(&file.path.to_string_lossy())
            }
            _ => false,
        };
        if !fd0_file_is_null
            && matches!(
                self.fd_table.read_endpoint(0),
                Some(
                    FdReadEndpoint::File(_)
                        | FdReadEndpoint::Text(_)
                        | FdReadEndpoint::ProcessSubstitution(_)
                )
            )
        {
            return self.read_virtual_fd_stdin(
                0,
                silent,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            );
        }
        if fd0_file_is_null {
            if let Some(line) = self.read_virtual_fd_stdin(
                0,
                silent,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            ) {
                return Some(line);
            }
        }

        // If FUNCTION_STDIN is set (from heredoc or redirect), only read from it.
        // Do NOT fall through to process stdin - that would block on the terminal.
        if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
            return self.read_function_stdin(
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            );
        }

        if let Some(line) = self.read_virtual_fd_stdin(
            0,
            silent,
            delimiter,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ) {
            return Some(line);
        }

        if self.fd_table.is_closed(0) {
            return None;
        }

        // GNU builtin_read reads ONE descriptor: fd 0 exactly as
        // do_redirections bound it (read.def:294; redir.c:767-955). When
        // the fd table owns fd 0 as a real endpoint — the enclosing
        // compound's `done < file` binding, an `exec 0<` persistent fd, a
        // virtual text fd — the None above IS EOF on that descriptor:
        // read.def:762-768 breaks with eof=1 and :949 returns
        // EXECUTION_FAILURE. GNU has no second transport to fall through
        // to, so reaching for the inherited process stdin here would
        // block forever on the parent's still-open stdin pipe (readhang:
        // `while read -r f; do :; done < list.txt` never saw loop EOF).
        // The mirror → inherited chain below stays reachable only while
        // fd 0 designates the process stdin or has no fd-table entry.
        if self.fd_table.fd0_bound_away_from_process_stdin() {
            return None;
        }

        // niubash#684: the fd-0 probe above already routed an
        // InheritedProcessStdin endpoint through the inherited reader
        // (read_virtual_fd_stdin), and it delivered the descriptor's
        // EOF or hard error. The mirror → inherited chain would ask the
        // SAME descriptor a second time — re-blocking and consuming the
        // next input line as a record — where GNU reads one descriptor
        // once (read.def:294) and ends the builtin at its EOF
        // (read.def:767, :949).
        if self.read_process_stdin_eof || self.fd_table.read_error.is_some() {
            return None;
        }

        self.read_function_stdin(delimiter, char_limit, exact_char_limit, escape_aware, raw)
            .or_else(|| {
                self.read_inherited_process_stdin(
                    silent,
                    delimiter,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                )
            })
    }
}
