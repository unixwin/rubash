use super::READ_USAGE;
use crate::executor::*;

impl Executor {
    /// Whether apply_redirect_setup_side_effects, which `read` has just
    /// run successfully, performed this very open: a plain filesystem
    /// `< word` of the command's own list. GNU opens a redirection once
    /// (redir.c do_redirections -> redir_open). Fd-alias, device and net
    /// spellings keep the positional probe, whose answer depends on
    /// their place in the list.
    pub(super) fn read_input_probed_by_setup(
        &self,
        cmd: &CommandNode,
        redirect: &crate::parser::Redirect,
        target: &str,
    ) -> bool {
        redirect_target_fd(target).is_none()
            && crate::executor::execution_misc::dev_stdio_redirect_fd(target).is_none()
            && !crate::special_paths::is_net_redirect_target(target)
            && matches!(
                crate::special_paths::classify_special_path(target),
                crate::special_paths::SpecialPathClass::Filesystem
            )
            && cmd.redirects.iter().any(|entry| {
                entry.kind == crate::parser::RedirectKind::Input
                    && entry.fd.unwrap_or(0) == 0
                    && entry.fd_var.is_none()
                    && entry.target == redirect.target
                    && !crate::executor::support_names::is_injected_group_redirect(entry)
            })
    }

    /// GNU builtins/read.def: an argument-taking option letter appearing
    /// last in its word with no following word is a usage error —
    /// `read: -X: option requires an argument` plus the usage line,
    /// status 2 (the shape the -a/-t/-u arms already emit). rubash#1470:
    /// the -d/-n/-N/-i/-p arms used to swallow the missing argument
    /// silently (delimiter defaulted to NUL, char limit and prompt and
    /// initial text to none) and start reading — a trailing `read -n` in
    /// a script hung on stdin instead of failing.
    pub(super) fn read_missing_argument(
        &mut self,
        cmd: &CommandNode,
        stderr: &mut Vec<u8>,
        letter: char,
    ) -> i32 {
        let _ = writeln!(
            stderr,
            "{}read: -{letter}: option requires an argument",
            self.diagnostic_prefix()
        );
        let _ = writeln!(stderr, "{READ_USAGE}");
        self.finish_read_error(cmd, stderr, 2)
    }

    /// GNU builtins/read.def:316 takes the -p prompt as the
    /// word-expanded argument; read.def:670-674 prints those bytes
    /// verbatim and read.def:697 hands them to the line editor. The
    /// expansion pass carries control bytes as raw-byte marker pairs,
    /// so the display boundary decodes them (rubash#2883, the decode
    /// half of #2878's prompt-channel treatment). There is NO strip
    /// step on this channel: unlike PS0/PS1/PS2/PS4, the read prompt
    /// never passes a template stage that manufactures prompt-ignore
    /// markers, so a literal 0x01/0x02 in the expanded word is prompt
    /// DATA (e.g. from $'\001') and GNU's fprintf emits it verbatim —
    /// the #2883 pin proves a strip would eat it. Pair-encoded
    /// 0x01/0x02 decode back to the same data bytes and survive.
    /// Both read-prompt consumers (the stderr print above and the
    /// editor's `read_edit_prompt`) funnel here.
    pub(super) fn expand_read_prompt(&self, text: &str) -> String {
        let expanded = self.expand_word(text);
        crate::executor::prompt_expansion::decode_prompt_transport(&expanded)
    }

    pub(super) fn read_prompt_should_display(
        &self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
    ) -> bool {
        // read.def:476-491 checks the effective input, including here
        // documents that are materialized outside the process fd table.
        let fd = read_fd.unwrap_or(0);
        if cmd
            .heredoc_redirects
            .iter()
            .any(|r| r.fd.unwrap_or(0) == fd)
            || (fd == 0
                && (cmd.heredoc.is_some()
                    || cmd.heredoc_body.is_some()
                    || cmd.here_string.is_some()
                    || cmd.here_string_carrier.is_some()))
            || self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            || command_redirects_stdin(cmd)
            || command_closes_stdin(cmd)
        {
            return false;
        }

        // GNU builtins/read.def:476-491: the -p prompt is printed iff
        // the descriptor `read` reads from is a terminal — the shell's
        // own interactivity is irrelevant (pty-verified GNU 5.3.20: a
        // script FILE whose stdin is a tty shows the prompt; rubash
        // #1255). The old blanket ban on script runs
        // (__RUBASH_SCRIPT_NAME) inverted that rule. Probe the bound
        // endpoint the way redirect_target_is_terminal does.
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                crate::fd::is_console_handle(crate::fd::process_std_handle(0))
            }
            Some(_) => false,
            None => crate::fd::is_console_handle(fd as crate::fd::HANDLE),
        }
    }

    /// `before` is the list position the descriptor's state is judged
    /// at (rubash#3999): `cmd.redirects.len()` for a `-u fd` read —
    /// GNU applies the whole list before the builtin runs
    /// (redir.c:237 do_redirections) — and the dup entry's own index
    /// for a `<&N` source, whose dup2 sees only the entries before
    /// it. Undo saves an earlier entry earned are live descriptors
    /// at that position (add_undo_redirect, redir.c:1296), resolved
    /// through the same walk space the #3998 gate uses
    /// (fd_walk_register_saves) — never a second save channel.
    pub(super) fn read_fd_is_available(&self, cmd: &CommandNode, fd: u32, before: usize) -> bool {
        if self.coproc_read_file(fd).is_some() || (fd == 0 && self.first_coproc_read().is_some()) {
            return true;
        }
        // A move redirection `<&N-`/`>&N-` closed fd N for this command's
        // duration (make_cmd.c:704-718 → redir.c:1159-1166 close), so
        // `read -u 5 x <&5-` sees fd 5 invalid exactly like GNU's
        // read.def:377-381 sh_validfd check (verified vs WSL GNU 5.3.0).
        // The close lives inside the `redir_fd != redirector` guard
        // (redir.c:1128): `read x <&0-` is a complete no-op and leaves the
        // descriptor open (rubash#938).
        if let Some(redirect) = cmd.redirect_in.as_deref() {
            let target = self.expand_redirect_target(redirect);
            if redirect_target_fd_and_move(&target) == Some((fd, true))
                && redirect.fd.unwrap_or(0) != fd
            {
                return false;
            }
        }
        // fd 0 is a descriptor whenever the table recorded no explicit
        // close — the same F_GETFD rule sh_validfd applies (and the same
        // stdio-always-open rule validate_builtin_dup_source uses). A
        // pipeline stage's fd 0 can carry no fd-table endpoint yet still
        // be a perfectly valid read target on the transports below.
        if fd == 0 {
            return !self.fd_table.is_closed(0);
        }
        // rubash#2305: the command's own list redefines the
        // descriptor before the builtin runs (redir.c:237
        // do_redirections), so availability is judged on the
        // REDIRECTED state: an own close makes the fd invalid even
        // over an ambient entry, and an own dup defers to its
        // source's availability. rubash#3999: positioned at `before`
        // — a dup source is judged where its dup2 runs, not against
        // the whole list's final state.
        if let Some(available) = self.own_input_binding_availability_before(cmd, fd, Some(before)) {
            return available;
        }
        // rubash#3999: an undo save an earlier entry earned is a live
        // descriptor at this position — the fd table cannot see it,
        // so the walk space (fd_walk_register_saves) judges it: a
        // TableSlot or File binding is open, a Closed binding is
        // not, and an absent binding defers to the ambient checks.
        match self.in_list_walk_binding(cmd, before, fd) {
            Some(crate::executor::trap_exec::FdWalkBinding::TableSlot(_))
            | Some(crate::executor::trap_exec::FdWalkBinding::File(_)) => return true,
            Some(crate::executor::trap_exec::FdWalkBinding::Closed) => return false,
            _ => {}
        }
        // rubash#3774: an own OUTPUT winner leaves the descriptor
        // open but write-only (`read -u 3 x 3>file`). sh_validfd
        // judges the REDIRECTED state (read.def:377-381), so the
        // descriptor counts as available here and the read itself
        // fails EBADF in the funnel (read.def:911) — reporting it
        // unavailable at this gate would misstate an open fd as an
        // invalid one.
        if self.own_list_leaves_fd_write_only(cmd, fd, before) {
            return true;
        }
        if self.fd_table.is_open_for_read(fd) {
            return true;
        }
        if cmd
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.fd == Some(fd) && redirect.body.is_some())
        {
            return true;
        }
        if cmd.redirect_in.as_deref().is_some_and(|redirect| {
            redirect.fd == Some(fd)
                && !is_closed_redirect_target(&self.expand_redirect_target(redirect))
        }) {
            return true;
        }
        // rubash#1296: a numbered input redirect attached to the read
        // command itself (`read -u 3 x 3< file`) lives in cmd.redirects,
        // not redirect_in — the same dual-store lookup mapfile performs.
        cmd.redirects.iter().rev().any(|redirect| {
            redirect.fd == Some(fd)
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                )
                && !is_closed_redirect_target(&self.expand_redirect_target(redirect))
        })
    }

    pub(super) fn read_timeout_zero_status(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        onechar: bool,
    ) -> i32 {
        // GNU builtins/read.def:395-398 + lib/sh/input_avail.c: the
        // status is input_avail(fd) on the very descriptor the read
        // would use — a zero-timeout select(). EOF, HUP and error
        // conditions all report readable, exactly as poll() reports
        // them Ready; a live pipe or terminal with nothing ready is
        // the only failure. `-u 0` polls fd 0 itself.
        let fd = read_fd.unwrap_or(0);
        if self.fd_table.is_closed(fd) || (fd == 0 && command_closes_stdin(cmd)) {
            return 1;
        }
        // Materialized command-attached inputs carry their bytes
        // in-process (heredoc body, herestring/stdin string, function
        // stdin): the descriptor GNU would poll already holds them.
        if cmd.heredoc_redirects.iter().any(|redirect| {
            redirect.fd.unwrap_or(0) == fd
                && (redirect.body.is_some() || redirect.body_carrier.is_some())
        }) {
            return 0;
        }
        if fd == 0 {
            // rubash#3945: the fd-0 short-circuit used to consult
            // stdin_string_for_command_mut, whose contract is
            // CONSUMPTION — a staged FUNCTION_STDIN mirror advances its
            // offset to the end and an exec-bound fd-0 File endpoint is
            // slurped to EOF — so `read -t 0` blocked on a producer that
            // had not written yet and ate the pending input, both faces
            // GNU's read.def:395-398 early return forbids (it is
            // input_avail(fd): a poll, never a read). Judge the
            // in-process carriers without consuming:
            // - a staged FUNCTION_STDIN buffer with a production
            //   schedule (rubash#1141 pipeline staging) answers on the
            //   schedule's virtual clock — bytes the producer has not
            //   emitted yet are not available, however long the
            //   materialization already waited; an unscheduled staged
            //   buffer is a temp-file shape, always readable;
            // - heredoc / here-string bodies are in-process text, the
            //   same temp-file shape.
            if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
                let staged_len = self
                    .shell_state
                    .env_vars
                    .get(FUNCTION_STDIN)
                    .map(|value| value.len())
                    .unwrap_or(0);
                let staged_offset = self
                    .shell_state
                    .env_vars
                    .get(FUNCTION_STDIN_OFFSET)
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                let ready = self
                    .timed_stdin
                    .as_ref()
                    .filter(|timing| timing.borrow().matches_len(staged_len))
                    .map(|timing| timing.borrow().available_now(staged_offset))
                    .unwrap_or(true);
                return i32::from(!ready);
            }
            if cmd.heredoc.is_some()
                || cmd.heredoc_body.is_some()
                || cmd.here_string.is_some()
                || cmd.here_string_carrier.is_some()
                || cmd.heredoc_redirects.iter().any(|redirect| {
                    redirect.fd.unwrap_or(0) == 0
                        && (redirect.body.is_some() || redirect.body_carrier.is_some())
                })
            {
                return 0;
            }
        }
        // read.def:398 polls the redirected descriptor. A regular file
        // attached to this command shadows the ambient terminal or pipe.
        if self.read_redirect_is_regular_file(cmd, fd) {
            return 0;
        }
        if let Some(status) = self.read_timeout_zero_poll(fd, onechar) {
            return status;
        }
        // Command-attached redirects that never entered the fd table
        // (rubash#1296 dual-store): an opened source is readable, a
        // `<&-` target is not.
        if cmd.redirect_in.as_deref().is_some_and(|redirect| {
            redirect.fd.unwrap_or(0) == fd
                && !is_closed_redirect_target(&self.expand_redirect_target(redirect))
        }) {
            return 0;
        }
        if cmd.redirects.iter().rev().any(|redirect| {
            redirect.fd == Some(fd)
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                )
                && !is_closed_redirect_target(&self.expand_redirect_target(redirect))
        }) {
            return 0;
        }
        if fd == 0 {
            // No table entry for fd 0: the descriptor is the process
            // stdin itself.
            return read_timeout_zero_poll_handle(crate::fd::process_std_handle(0), onechar);
        }
        1
    }

    /// The select()/poll() half of read_timeout_zero_status. Endpoints
    /// backed by a kernel object are polled for real: a live pipe with
    /// no data is NOT available even though the fd is open, and a
    /// terminal reports readiness in the requested input mode.
    /// Materialized text streams answer on their production
    /// schedule when one rides them (rubash#3945), else they are
    /// temp-file shapes — always ready.
    fn read_timeout_zero_poll(&self, fd: u32, onechar: bool) -> Option<i32> {
        let poll = |handle| Some(read_timeout_zero_poll_handle(handle, onechar));
        match self.fd_table.read_endpoint(fd) {
            // rubash#3945: a materialized text stream carrying a
            // production schedule stands for GNU's live pipe (rubash#1141)
            // — ready only once a byte past the stream offset has arrived
            // on the schedule's virtual clock. An unscheduled stream is
            // fully materialized (a temp-file shape) and always ready.
            Some(endpoint @ (FdReadEndpoint::Text(_) | FdReadEndpoint::ProcessSubstitution(_))) => {
                Some(
                    endpoint
                        .timed_text_stream_ready()
                        .map(|ready| i32::from(!ready))
                        .unwrap_or(0),
                )
            }
            Some(FdReadEndpoint::File(file)) => poll(file.handle),
            Some(FdReadEndpoint::CoprocStdout { fd, .. }) => poll(fd.handle),
            Some(FdReadEndpoint::InheritedProcessStdin) => poll(crate::fd::process_std_handle(0)),
            // rubash#1937: a directory endpoint's read fails at
            // once — it is as "ready" as a materialized source, and
            // the read itself reports EISDIR.
            Some(FdReadEndpoint::Directory) => Some(0),
            None => None,
        }
    }

    /// GNU read.def:443-458 + 499-519: arm the absolute read deadline for
    /// `-t secs` (or TMOUT when -t is absent). A regular-file input fd
    /// disables the timeout outright (fstat S_ISREG → tmsec = tmusec = 0).
    /// Buffered sources (heredoc, herestring, text endpoints) keep the
    /// deadline armed: GNU 5.3 sources them from a pipe, so
    /// check_read_timeout still fires if the deadline already elapsed.
    pub(super) fn arm_read_deadline(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        timeout_secs: Option<f64>,
    ) {
        let secs = timeout_secs.or_else(|| {
            self.shell_state
                .env_vars
                .get("TMOUT")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|t| t.is_finite() && *t >= 0.0)
        });
        let deadline = secs
            .filter(|s| *s > 0.0)
            .filter(|_| !self.read_input_is_regular_file(cmd, read_fd))
            .map(|s| std::time::Instant::now() + std::time::Duration::from_secs_f64(s));
        self.read_deadline = deadline;
        self.read_timed_out = false;
        self.read_interrupted_signal = None;
        self.read_sigint_guard_armed = false;
        self.fd_table.read_deadline = deadline;
        self.fd_table.read_timed_out = false;
    }

    /// Whether this `read` carries `-e`/`-E` (read.def:321-328 — both
    /// set `edit`). A getopt-faithful scan of the option words:
    /// argument-taking letters (a,d,i,n,p,t,u,N — read.def's optstring
    /// "Eersa:d:i:n:p:t:u:N:") consume the rest of their word or the
    /// next word, so an argument's text can never arm the editor, and
    /// the scan stops at `--`. (The combined-option parse arms consume
    /// these letters without tracking them, the same reason `silent`
    /// is derived post-hoc.)
    pub(super) fn read_edit_armed(words: &[String]) -> bool {
        let mut index = 1; // words[0] is the command name
        let mut armed = false;
        while let Some(word) = words.get(index) {
            index += 1;
            if word == "--" {
                break;
            }
            let Some(letters) = word.strip_prefix('-') else {
                continue;
            };
            if letters.is_empty() {
                continue;
            }
            let mut rest = letters.chars().peekable();
            let mut takes_next_word = false;
            while let Some(letter) = rest.next() {
                match letter {
                    'e' | 'E' => armed = true,
                    'a' | 'd' | 'i' | 'n' | 'p' | 't' | 'u' | 'N' => {
                        takes_next_word = rest.peek().is_none();
                        break;
                    }
                    _ => {}
                }
            }
            if takes_next_word {
                index += 1;
            }
        }
        armed
    }

    /// Merge and clear the rubash#1250 interrupt flag: an untrapped
    /// SIGINT consumed by a blocking read's slice poll. The caller maps
    /// it to 128+signal and assigns nothing (GNU read.def interrupted
    /// read: no `goto assign_vars`).
    pub(super) fn take_read_interrupted_signal(&mut self) -> Option<i32> {
        self.read_interrupted_signal.take()
    }

    /// Merge the fd-table timeout flag, clear the armed deadline, and report
    /// whether this read hit its timeout (caller maps that to 128+SIGALRM).
    pub(super) fn take_read_timed_out(&mut self) -> bool {
        let timed_out = self.read_timed_out || self.fd_table.read_timed_out;
        self.read_deadline = None;
        self.read_timed_out = false;
        self.fd_table.read_deadline = None;
        self.fd_table.read_timed_out = false;
        timed_out
    }

    /// Merge and clear the read.def:949 eof flag: the record read exhausted
    /// its input before the delimiter. The caller still assigns the partial
    /// record but returns EXECUTION_FAILURE.
    pub(super) fn take_read_eof_no_delimiter(&mut self) -> bool {
        let eof = self.read_eof_no_delimiter || self.fd_table.read_eof_no_delimiter;
        self.read_eof_no_delimiter = false;
        self.fd_table.read_eof_no_delimiter = false;
        eof
    }

    /// GNU read.def:499-505: `fstat(fd)` S_ISREG turns the timeout off —
    /// regular files are always readable, so `-t` can never expire on one.
    pub(super) fn read_input_is_regular_file(
        &self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
    ) -> bool {
        let fd = read_fd.unwrap_or(0);
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => return crate::fd::is_disk_file(file.handle),
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                return crate::fd::is_disk_file(crate::fd::process_std_handle(0));
            }
            Some(_) => return false,
            None => {}
        }
        self.read_redirect_is_regular_file(cmd, fd)
    }

    fn read_redirect_is_regular_file(&self, cmd: &CommandNode, fd: u32) -> bool {
        if fd == 0 {
            if let Some(redirect) = cmd.redirect_in.as_ref().filter(|r| r.fd.unwrap_or(0) == fd) {
                let target = self.expand_redirect_target(redirect);
                if !target.starts_with('&')
                    && !target.starts_with("<(")
                    && !is_closed_redirect_target(&target)
                {
                    // niubash#177: same operand resolution as
                    // open_input_redirect so `-t` sees the same regular
                    // file the read itself opens.
                    let path = self.session_path(crate::executor::path::windows_operand_file_path(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                        &self.shell_state.env_vars,
                    ));
                    return std::fs::metadata(&path)
                        .map(|m| m.is_file())
                        .unwrap_or(false);
                }
            }
        }
        false
    }

    /// rubash#3944: accept one `-d` option word. GNU read.def:385 takes
    /// the delimiter as the word's FIRST RAW BYTE (`delim = (unsigned
    /// char)*list_optarg`) — record it beside the widened char, whose
    /// own UTF-8 encoding starts with a different byte whenever the word
    /// is a lone byte >= 0x80 (the scanners must key on the word's byte,
    /// never the char's).
    pub(super) fn read_delimiter_word(&mut self, word: &str) -> char {
        self.read_delim_word_byte = Some(crate::executor::read_helpers::read_delimiter_first_byte(
            word,
        ));
        read_delimiter_char(word)
    }
}

/// One zero-timeout readability poll, GNU input_avail's shape:
/// Ready (data, EOF, HUP, or an error select() would also surface)
/// is success; a genuinely unready descriptor is failure.
fn read_timeout_zero_poll_handle(handle: crate::fd::HANDLE, onechar: bool) -> i32 {
    // Bash 5.4-devel read.def check_read_input: expose queued characters
    // for -n/-N or -d, then restore the tty without consuming any input.
    let _mode = if cfg!(unix) && onechar {
        crate::fd::enter_console_onechar_mode(handle)
    } else {
        None
    };
    match crate::fd::wait_readable(handle, std::time::Duration::ZERO) {
        crate::fd::ReadWait::Ready => 0,
        crate::fd::ReadWait::Timeout => 1,
    }
}

pub(super) fn parse_read_fd(value: &str) -> Result<u32, ()> {
    let fd = value.parse::<i32>().map_err(|_| ())?;
    u32::try_from(fd).map_err(|_| ())
}

pub(super) fn parse_read_timeout(value: &str) -> Result<f64, ()> {
    // Bash 5.4-devel lib/sh/uconvert.c accepts the LC_NUMERIC radix
    // alongside '.'. Keep the ordinary parser for existing spellings.
    let timeout = value.parse::<f64>().or_else(|_| {
        let radix = crate::locale::decimal_point();
        let (_, fraction) = value.split_once(radix).ok_or(())?;
        if radix == '.' || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return Err(());
        }
        value.replacen(radix, ".", 1).parse::<f64>().map_err(|_| ())
    })?;
    if !timeout.is_finite() || timeout < 0.0 {
        return Err(());
    }
    Ok(timeout)
}

pub(super) fn report_read_invalid_identifier(
    stderr: &mut Vec<u8>,
    diagnostic_prefix: &str,
    name: &str,
) {
    // GNU sh_invalidid prints the operand's text; W_ARRAYREF's in-band
    // ARRAYREF_FLAG prefix (execute_cmd.c:4366) is a word flag, not text.
    let name = crate::builtins::arrayref::take_arrayref_flag(name).1;
    let _ = writeln!(
        stderr,
        "{diagnostic_prefix}read: `{name}': not a valid identifier"
    );
}

pub(super) fn first_invalid_read_option(word: &str) -> Option<char> {
    let mut chars = word.chars();
    chars.next()?;
    chars.find(|ch| {
        !matches!(
            ch,
            // GNU read.def:308 optstring "Eersa:d:i:n:p:t:u:N:" (bash 5.3).
            // `-E` disables readline editing (inverse of `-e`); rubash#1407.
            'a' | 'd' | 'e' | 'E' | 'i' | 'n' | 'N' | 'p' | 'r' | 's' | 't' | 'u'
        )
    })
}

pub(super) fn command_closes_stdin(cmd: &CommandNode) -> bool {
    cmd.redirect_in
        .as_deref()
        .is_some_and(|redirect| redirect.fd.unwrap_or(0) == 0 && redirect.target == "&-")
}

pub(super) fn command_redirects_stdin(cmd: &CommandNode) -> bool {
    cmd.redirect_in
        .as_deref()
        .is_some_and(|redirect| redirect.fd.unwrap_or(0) == 0)
}

pub(super) fn redirected_input_fd(executor: &Executor, cmd: &CommandNode) -> Option<u32> {
    let redirect = cmd.redirect_in.as_deref()?;
    if !redirect.operator.contains('&') {
        return None;
    }
    let target = executor.expand_redirect_target(redirect);
    let target = target.strip_prefix('&').unwrap_or(&target);
    (target != "-")
        .then(|| target.parse::<u32>().ok())
        .flatten()
}
