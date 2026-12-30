use super::types::{FUNCTION_STDIN, FUNCTION_STDIN_OFFSET, INHERIT_PROCESS_STDIN};
use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

mod record_source;

use record_source::MapfilePullSource;
pub(in crate::executor) use record_source::{
    MapfileCallbackShare, MapfileRecordPuller, MapfileRecordSource,
};

fn parse_gnu_valid_number(value: &str) -> Option<i64> {
    // GNU general.c:262 legal_number: skip leading isspace, optional +/-,
    // decimal digits, and trailing blanks (' ' or '\t').
    let trimmed_start = value.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let trimmed = trimmed_start.trim_end_matches([' ', '\t']);
    if trimmed.is_empty() {
        return None;
    }
    let digits = trimmed
        .strip_prefix('+')
        .or_else(|| trimmed.strip_prefix('-'))
        .unwrap_or(trimmed);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<i64>().ok()
}

impl Executor {
    pub(in crate::executor) fn parse_mapfile_usize(
        &self,
        command_name: &str,
        value: &str,
        diagnostic: &str,
        stderr: &mut Vec<u8>,
    ) -> Result<usize, i32> {
        // GNU builtins/mapfile.def:266-305: valid_number(list_optarg, &intval)
        // followed by `intval < 0 || intval != (unsigned)intval`.
        parse_gnu_valid_number(value)
            .and_then(|n| u32::try_from(n).ok())
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| {
                let _ = writeln!(
                    stderr,
                    "{}{command_name}: {value}: {diagnostic}",
                    self.diagnostic_prefix()
                );
                1
            })
    }

    pub(in crate::executor) fn parse_mapfile_callback_quantum(
        &self,
        command_name: &str,
        value: &str,
        stderr: &mut Vec<u8>,
    ) -> Result<usize, i32> {
        let quantum =
            self.parse_mapfile_usize(command_name, value, "invalid callback quantum", stderr)?;
        if quantum == 0 {
            let _ = writeln!(
                stderr,
                "{}{command_name}: {value}: invalid callback quantum",
                self.diagnostic_prefix()
            );
            return Err(1);
        }
        Ok(quantum)
    }

    pub(in crate::executor) fn parse_mapfile_fd(
        &self,
        command_name: &str,
        value: &str,
        stderr: &mut Vec<u8>,
    ) -> Result<u32, i32> {
        // GNU builtins/mapfile.def:256-260: valid_number + (int)fd == intval && fd >= 0.
        parse_gnu_valid_number(value)
            .and_then(|fd| i32::try_from(fd).ok())
            .and_then(|fd| u32::try_from(fd).ok())
            .ok_or_else(|| {
                let _ = writeln!(
                    stderr,
                    "{}{command_name}: {value}: invalid file descriptor specification",
                    self.diagnostic_prefix()
                );
                1
            })
    }

    pub(in crate::executor) fn mapfile_bad_file_descriptor(
        &mut self,
        cmd: &CommandNode,
        command_name: &str,
        fd: u32,
        stderr: &mut Vec<u8>,
    ) -> i32 {
        let _ = writeln!(
            stderr,
            "{}{command_name}: {fd}: invalid file descriptor: Bad file descriptor",
            self.diagnostic_prefix()
        );
        self.finish_mapfile_error(cmd, stderr, 1)
    }

    pub(in crate::executor) fn mapfile_invalid_identifier(
        &mut self,
        cmd: &CommandNode,
        command_name: &str,
        name: &str,
        stderr: &mut Vec<u8>,
    ) -> i32 {
        let _ = writeln!(
            stderr,
            "{}{command_name}: `{name}': not a valid identifier",
            self.diagnostic_prefix()
        );
        self.finish_mapfile_error(cmd, stderr, 1)
    }

    /// GNU builtins/mapfile.def:330: `builtin_error (_("empty array variable
    /// name"))` for an empty array name argument.
    pub(in crate::executor) fn mapfile_empty_array_name(
        &mut self,
        cmd: &CommandNode,
        command_name: &str,
        stderr: &mut Vec<u8>,
    ) -> i32 {
        let _ = writeln!(
            stderr,
            "{}{command_name}: empty array variable name",
            self.diagnostic_prefix()
        );
        self.finish_mapfile_error(cmd, stderr, 2)
    }

    pub(in crate::executor) fn mapfile_missing_option_argument(
        &mut self,
        cmd: &CommandNode,
        command_name: &str,
        option: &str,
        stderr: &mut Vec<u8>,
    ) -> i32 {
        let _ = writeln!(
            stderr,
            "{}{command_name}: -{option}: option requires an argument",
            self.diagnostic_prefix()
        );
        self.print_mapfile_usage(command_name, stderr);
        self.finish_mapfile_error(cmd, stderr, 2)
    }

    pub(in crate::executor) fn mapfile_invalid_option(
        &mut self,
        cmd: &CommandNode,
        command_name: &str,
        option: char,
        stderr: &mut Vec<u8>,
    ) -> i32 {
        let _ = writeln!(
            stderr,
            "{}{command_name}: -{option}: invalid option",
            self.diagnostic_prefix()
        );
        self.print_mapfile_usage(command_name, stderr);
        self.finish_mapfile_error(cmd, stderr, 2)
    }

    pub(in crate::executor) fn print_mapfile_usage(
        &self,
        command_name: &str,
        stderr: &mut Vec<u8>,
    ) {
        let _ = writeln!(
            stderr,
            "{command_name}: usage: {command_name} [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]"
        );
    }

    pub(in crate::executor) fn finish_mapfile_error(
        &mut self,
        cmd: &CommandNode,
        stderr: &[u8],
        status: i32,
    ) -> i32 {
        if self
            .write_buffered_builtin_output(cmd, &[], stderr)
            .is_err()
        {
            return 1;
        }
        status
    }

    pub(in crate::executor) fn mapfile_input_for_command(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
    ) -> Option<String> {
        // GNU mapfile.def: `-u fd` selects the descriptor zgetline reads;
        // `-u 0` names fd 0 itself, so it is the ordinary fd-0 read below
        // — the FUNCTION_STDIN mirror a pipeline stage parks its input on
        // — not a numbered-fd serve (read.def's `-u` has the same rule;
        // rubash#1207: `mapfile -u 0` from a pipe returned an empty array).
        let Some(fd) = read_fd.filter(|fd| *fd != 0) else {
            // mapfile preserves carriage returns from CRLF input files. The generic
            // stdin helper is text-oriented, so use the raw-byte reader for a plain
            // fd-0 file redirect before falling back to heredoc/process-substitution
            // and inherited stdin handling.
            if let Some(redirect) = &cmd.redirect_in {
                if redirect.fd.unwrap_or(0) == 0 {
                    let target = self.expand_redirect_target(redirect);
                    // rubash#3660: an fd-alias spelling names a
                    // descriptor in the shell's fd table, never a
                    // filesystem path (see mapfile_record_source) —
                    // skip the raw file slurp so the string ladder
                    // below serves the alias from the table.
                    if super::execution_misc::dev_stdio_redirect_fd(&target).is_none()
                        && !target.starts_with("<(")
                        && !is_closed_redirect_target(&target)
                    {
                        // niubash#177: same operand resolution as
                        // open_input_redirect — a virtual-root input
                        // operand may exist only under its `.exe` spelling.
                        let path =
                            self.session_path(crate::executor::path::windows_operand_file_path(
                                shell_path_to_windows(&target, &self.shell_state.env_vars),
                                &self.shell_state.env_vars,
                            ));
                        // rubash#1903: mapfile's fd-0 redirect slurp
                        // takes a fifo marker's stream through the
                        // rendezvous, not the marker bytes (same family
                        // as read_redirected_fd).
                        #[cfg(windows)]
                        if let Some(Ok(bytes)) = crate::winuxcmd_fifo::slurp_marker_bytes(
                            &path,
                            &self.shell_state.env_vars,
                        ) {
                            return Some(
                                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes),
                            );
                        }
                        if let Ok(input) =
                            crate::executor::substitution_metadata::read_shell_input_file(path)
                        {
                            return Some(input);
                        }
                    }
                }
            }
            if let Some(input) = self.stdin_string_for_command_mut(cmd) {
                return Some(input);
            }
            // A compound `< file` binds fd 0 to the real shared-offset
            // handle (with_command_input_redirects_inner, rubash#260) with
            // no FUNCTION_STDIN mirror — mapfile without -u reads that
            // descriptor to EOF, exactly like GNU mapfile.def on fd 0.
            if self.fd_table.is_open_for_read(0) {
                if let Some(input) = self.fd_table.read_all_text(0) {
                    return Some(input);
                }
            }
            // Fallback: read from inherited process stdin when INHERIT_PROCESS_STDIN is set
            // (e.g., printf '...' | rubash -c 'mapfile arr')
            if self
                .shell_state
                .env_vars
                .get(INHERIT_PROCESS_STDIN)
                .map(String::as_str)
                == Some("1")
            {
                return self.read_inherited_process_stdin_to_string();
            }
            return None;
        };

        // rubash#2305: same own-list discipline as the `read -u`
        // serve — the command's own list is authoritative for the
        // descriptor (redir.c:237 do_redirections), so a heredoc or
        // dup own binding serves BEFORE the ambient table entry;
        // the historic order (own file, ambient, own heredoc last)
        // let an ambient same-fd binding shadow the effective one.
        match self.own_input_binding_scan(cmd, fd, None) {
            Some((_position, super::read_redirected_fd::OwnInputBinding::Heredoc)) => {
                return self.mapfile_heredoc_fd_input(cmd, fd);
            }
            Some((dup_position, super::read_redirected_fd::OwnInputBinding::Duplicate(source)))
                if source != fd =>
            {
                return self.mapfile_dup_fd_input(cmd, source, dup_position);
            }
            Some((_position, super::read_redirected_fd::OwnInputBinding::Close)) => return None,
            _ => {}
        }
        if let Some(input) = self.mapfile_redirected_fd_input(cmd, fd) {
            return Some(input);
        }
        if let Some(input) = self.mapfile_virtual_fd_input(fd) {
            return Some(input);
        }
        self.mapfile_heredoc_fd_input(cmd, fd)
    }

    /// Slurp counterpart of read_dup_fd_input (rubash#2305): a
    /// Duplicate own binding copies the source's binding as of the
    /// dup's position — follow the source through the own list
    /// first, then to the ambient descriptor state. rubash#2314:
    /// positioned like the read chase — each step resolves against
    /// the entries before the current bound and a list-sourced
    /// winner is served entry-exactly (the `_at` serves).
    fn mapfile_dup_fd_input(
        &mut self,
        cmd: &CommandNode,
        source: u32,
        dup_position: Option<usize>,
    ) -> Option<String> {
        let mut current = source;
        let mut bound = dup_position;
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert((current, bound)) {
                return None;
            }
            match self.own_input_binding_scan(cmd, current, bound) {
                Some((Some(index), super::read_redirected_fd::OwnInputBinding::File)) => {
                    return self.mapfile_redirected_fd_input_at(cmd, current, index);
                }
                Some((None, super::read_redirected_fd::OwnInputBinding::File)) => {
                    return self.mapfile_redirected_fd_input(cmd, current);
                }
                Some((Some(index), super::read_redirected_fd::OwnInputBinding::Heredoc)) => {
                    return self.mapfile_heredoc_fd_input_at(cmd, current, index);
                }
                Some((None, super::read_redirected_fd::OwnInputBinding::Heredoc)) => {
                    return self.mapfile_heredoc_fd_input(cmd, current);
                }
                Some((position, super::read_redirected_fd::OwnInputBinding::Duplicate(next))) => {
                    current = next;
                    bound = position;
                }
                Some((_position, super::read_redirected_fd::OwnInputBinding::Close)) => {
                    return None
                }
                None => break,
            }
        }
        self.mapfile_virtual_fd_input(current)
    }

    pub(in crate::executor) fn mapfile_fd_is_available(&self, cmd: &CommandNode, fd: u32) -> bool {
        // rubash#2305: same own-list walk as the `read` gate — an
        // own close makes the fd invalid even over an ambient open
        // entry (GNU mapfile.def validates the redirected
        // descriptor), an own dup defers to its source's state.
        if let Some(available) = self.own_input_binding_availability(cmd, fd) {
            return available;
        }
        if self.fd_table.is_open_for_read(fd) {
            return true;
        }
        // GNU builtins/mapfile.def:258 validates with sh_validfd: the
        // descriptor must be open in the shell. fd 0's open transports
        // are wider than the fd table — the FUNCTION_STDIN mirror a
        // pipeline stage parks its input on, and the inherited process
        // stdin — and mapfile_input_for_command's fd-0 serve consults
        // exactly those, so the gate must agree with the serve
        // (rubash#2534: `printf … | { mapfile -u 0 arr; }` reported
        // EBADF at the gate while the serve path held the bytes). The
        // mirror only counts while fd 0 is not closed, mirroring the
        // serve's own condition in stdin_string_for_command_mut.
        if fd == 0
            && ((!self.fd_table.is_closed(0)
                && self.shell_state.env_vars.contains_key(FUNCTION_STDIN))
                || self
                    .shell_state
                    .env_vars
                    .get(INHERIT_PROCESS_STDIN)
                    .map(String::as_str)
                    == Some("1"))
        {
            return true;
        }
        if cmd
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.fd == Some(fd) && redirect.body.is_some())
        {
            return true;
        }
        cmd.redirects.iter().rev().any(|redirect| {
            redirect.fd == Some(fd)
                && !is_closed_redirect_target(&self.expand_redirect_target(redirect))
        })
    }

    fn mapfile_redirected_fd_input(&mut self, cmd: &CommandNode, fd: u32) -> Option<String> {
        // Redirections are applied in source order; the last matching input
        // redirect is the descriptor's effective source.
        let redirect = cmd
            .redirects
            .iter()
            .rev()
            .find(|redirect| redirect.fd == Some(fd))?;

        self.mapfile_redirected_fd_input_entry(redirect)
    }

    /// Entry-exact counterpart (rubash#2314): serve from the input
    /// entry AT `index` in the command's own list — the entry a
    /// positioned binding scan resolved as the winner.
    fn mapfile_redirected_fd_input_at(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
        index: usize,
    ) -> Option<String> {
        let redirect = cmd
            .redirects
            .iter()
            .take(index + 1)
            .rev()
            .find(|redirect| {
                redirect.fd == Some(fd)
                    && matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                    )
            })?;
        self.mapfile_redirected_fd_input_entry(redirect)
    }

    fn mapfile_redirected_fd_input_entry(
        &mut self,
        redirect: &crate::parser::Redirect,
    ) -> Option<String> {
        if let Some(source) = redirect
            .target
            .strip_prefix("<(")
            .and_then(|target| target.strip_suffix(')'))
        {
            return self.process_substitution_output(source);
        }

        let target = self.expand_redirect_target(redirect);
        if is_closed_redirect_target(&target) {
            return None;
        }
        // rubash#2235: an fd-alias target (/dev/fd/N, /proc/self/fd/N)
        // names the fd table's endpoint at N (the rubash#1963 alias
        // layer) — above all a list-level input procsub the
        // materializer rewrote to exactly this spelling. Drain the
        // endpoint through the alias service (mapfile reads to EOF
        // by design); reading the spelling as a filesystem path
        // would read the process's unrelated real fd N.
        if let Some(alias_fd) = dev_stdio_redirect_fd(&target) {
            if self.fd_table.read_endpoint(alias_fd).is_some() {
                let mut file = self.open_fd_read_endpoint(alias_fd, &target).ok()?;
                let mut input = String::new();
                use std::io::Read as _;
                file.read_to_string(&mut input).ok()?;
                return Some(input);
            }
        }
        // niubash#177: same operand resolution as open_input_redirect —
        // a virtual-root input operand may exist only under its `.exe`
        // spelling on disk.
        let path = self.session_path(crate::executor::path::windows_operand_file_path(
            shell_path_to_windows(&target, &self.shell_state.env_vars),
            &self.shell_state.env_vars,
        ));
        if redirect.append {
            let _ = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path);
        }
        fs::read_to_string(path).ok()
    }

    fn mapfile_virtual_fd_input(&mut self, fd: u32) -> Option<String> {
        if self.fd_table.is_open_for_read(fd) {
            if let Some(input) = self.fd_table.read_all_text(fd) {
                if let Some(offset) = self.fd_table.input_offset(fd) {
                    self.shell_state
                        .env_vars
                        .insert(fd_stdin_offset_key(fd), offset.to_string());
                }
                return Some(input);
            }
        }
        if matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::InheritedProcessStdin)
        ) {
            return self.read_inherited_process_stdin_to_string();
        }
        None
    }

    fn mapfile_heredoc_fd_input(&mut self, cmd: &CommandNode, fd: u32) -> Option<String> {
        let redirect = cmd
            .heredoc_redirects
            .iter()
            .rev()
            .find(|redirect| redirect.fd == Some(fd))?;
        self.mapfile_heredoc_fd_input_entry(redirect)
    }

    /// Entry-exact counterpart (rubash#2314): serve the body of the
    /// heredoc entry AT `index` in the command's own list, via the
    /// same ordinal correlation as read_heredoc_fd_input_at.
    fn mapfile_heredoc_fd_input_at(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
        index: usize,
    ) -> Option<String> {
        let winner = cmd.redirects.get(index)?;
        let want_string = matches!(winner.kind, crate::parser::RedirectKind::HereString);
        let ordinal = cmd.redirects[..index]
            .iter()
            .filter(|entry| {
                matches!(
                    entry.kind,
                    crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
                ) && matches!(entry.kind, crate::parser::RedirectKind::HereString) == want_string
                    && entry.fd == Some(fd)
            })
            .count();
        let redirect = cmd
            .heredoc_redirects
            .iter()
            .filter(|entry| entry.fd == Some(fd) && entry.here_string == want_string)
            .nth(ordinal)?;
        self.mapfile_heredoc_fd_input_entry(redirect)
    }

    fn mapfile_heredoc_fd_input_entry(
        &mut self,
        redirect: &crate::parser::HereDocRedirect,
    ) -> Option<String> {
        if redirect.body_carrier.is_some() {
            let mut input = if redirect.here_string {
                self.expand_here_string_mut_from_carrier(&redirect.body_carrier)
            } else {
                self.expand_heredoc_body_mut_from_carrier(&redirect.body_carrier)
            };
            if redirect.here_string {
                input.push('\n');
            }
            return Some(input);
        }
        let body = redirect.body.as_deref()?;
        if let Some(word) = body.strip_prefix(STORAGE_WORD_PREFIX) {
            let mut input =
                decode_ansi_c_quoted_word(word).unwrap_or_else(|| self.expand_word(word));
            input.push('\n');
            return Some(input);
        }
        Some(self.expand_heredoc_body_mut(body))
    }

    /// GNU builtins/mapfile.def:108-128 run_callback: the callback
    /// string is NOT word-split — bash builds
    /// `"<callback> <curindex> <sh_single_quote(curline)>"` and hands
    /// it to evalstring (parse_and_execute). Quotes, `;` lists and
    /// redirections inside the callback therefore work, and the line
    /// arrives as exactly one argument (single-quoted, so never
    /// glob-expanded). mapfile discards run_callback's exit status;
    /// only a hard executor error propagates here (rubash#1586).
    pub(in crate::executor) fn execute_mapfile_callback(
        &mut self,
        callback: &str,
        index: usize,
        value: &str,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let source = format!("{callback} {index} {}", mapfile_single_quote(value));
        let caller_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        self.execute_eval_source(&source, caller_line, cmd, false)
    }

    /// GNU builtins/mapfile.def:181-214 read_array: zgetline pulls one
    /// record at a time from the fd and the callback fires DURING the
    /// read — for each quantum-th kept record, BEFORE that record is
    /// bound (run_callback precedes bind_array_variable), so the
    /// callback observes the array holding only the earlier records,
    /// and a producer on the other end of the pipe can react to the
    /// callback before writing more. The slurp-then-fire shape this
    /// replaces bound everything first and deadlocked such producers
    /// (rubash#1586). This driver is used only when -C is present; the
    /// callback-free path keeps its whole-input fast path.
    ///
    /// Returns Ok(None) when no input source exists (the caller then
    /// takes its usual clear-and-report tail), Ok(Some(status)) when
    /// the read ran.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::executor) fn execute_mapfile_with_callback(
        &mut self,
        cmd: &CommandNode,
        name: &str,
        delimiter: Option<u8>,
        trim_newline: bool,
        skip: usize,
        count: Option<usize>,
        origin: Option<usize>,
        callback: &str,
        callback_quantum: usize,
        read_fd: Option<u32>,
        stderr: &[u8],
    ) -> Result<Option<i32>, ExecuteError> {
        let Some(mut source) = self.mapfile_record_source(cmd, read_fd, true) else {
            return Ok(None);
        };
        let start = origin.unwrap_or(0);
        let mut entries: std::collections::BTreeMap<usize, String> = if origin.is_some() {
            // -O keeps the existing elements; seed the live binding
            // bookkeeping from the current value.
            self.shell_state
                .env_vars
                .get(name)
                .map(|current| indexed_array_entries(current))
                .unwrap_or_default()
        } else {
            // A fresh read clears the array up front (mapfile.def
            // read_array with no -O starts from an empty array), so a
            // callback inspecting the array mid-read sees exactly the
            // records bound so far.
            sync_typed_indexed_array(
                &mut self.shell_state.variables,
                name,
                &std::collections::BTreeMap::new(),
            );
            self.shell_state.env_vars.insert(
                name.to_string(),
                format_indexed_array_storage(std::collections::BTreeMap::new()),
            );
            std::collections::BTreeMap::new()
        };
        mark_env_name(&mut self.shell_state.env_vars, "__RUBASH_ARRAY_VARS", name);
        let mut needs_convert = self.shell_state.env_vars.attr_of(name).integer
            || is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, name)
            || is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, name)
            || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name);
        let limit = count.filter(|limit| *limit > 0);
        let mut kept = 0usize;
        let mut skipped = 0usize;
        loop {
            if limit.is_some_and(|limit| kept >= limit) {
                break;
            }
            let Some(record) = source.next_record(delimiter.unwrap_or(b'\n'), trim_newline) else {
                break;
            };
            if skipped < skip {
                skipped += 1;
                continue;
            }
            let target = start + kept;
            kept += 1;
            if kept.is_multiple_of(callback_quantum) {
                // GNU syncs the fd offset to the consumed boundary
                // before run_callback when reads are buffered
                // (zsyncfd, mapfile.def:195) — a callback reading the
                // same fd must see exactly the unconsumed bytes.
                self.mapfile_source_sync(&mut source);
                // rubash#3660: the callback runs in-process on the
                // builtin's input descriptor (mapfile.def:108-131),
                // so bind the record source's own stream to that
                // descriptor for the invocation — a callback `read`
                // then consumes the shared stream, interleaved with
                // the driver's records, instead of the shell's
                // ambient stdin.
                let input_fd = read_fd.unwrap_or(0);
                // Snapshot of the array's mirror value: an exact copy, so
                // "unchanged" below is a byte comparison, never a guess
                // (VarTable's write epochs cover only tracked cells).
                let before = self.shell_state.env_vars.get(name).cloned();
                let share = source.begin_callback_share(self, input_fd);
                let callback_result = self.execute_mapfile_callback(callback, target, &record, cmd);
                source.end_callback_share(self, input_fd, share);
                if let Err(error) = callback_result {
                    source.unstage_mirror(self);
                    return Err(error);
                }
                // A3-F4: GNU mapfile.def:142-218 re-looks-up the array
                // after run_callback ("Bad things can happen if the
                // callback modifies ENTRY... so we look it up again
                // every time"), so a callback that resets or unsets
                // the target array is observed, not clobbered by the
                // driver's local entry map at the final render.
                // The re-read is a full parse of the rendered array (a
                // BTreeMap rebuild), so doing it after every callback made
                // `mapfile -C cb -c 1` O(n^2) in allocations (~100x GNU at
                // 5000 lines). When the mirror value is byte-identical to
                // the snapshot taken before the callback, the re-read
                // would return exactly the driver's map: skip it.
                if before.is_none() || self.shell_state.env_vars.get(name) != before.as_ref() {
                    entries = self
                        .shell_state
                        .env_vars
                        .get(name)
                        .map(|current| indexed_array_entries(current))
                        .unwrap_or_default();
                }
                // GNU mapfile.def:199-204 rebinds after every callback.
                // Attributes can change without changing the array mirror.
                needs_convert = self.shell_state.env_vars.attr_of(name).integer
                    || is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, name)
                    || is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, name)
                    || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name);
            }
            // rubash#3659: the callback above received the raw record
            // (GNU mapfile.def:195-203); the attribute conversion applies
            // at the bind, like bind_array_element.
            let record = if needs_convert {
                self.convert_array_element_value(name, &record)
            } else {
                record
            };
            let previous_max = entries.keys().next_back().copied();
            entries.insert(target, record.clone());
            self.bind_mapfile_element_live(name, &entries, target, &record, previous_max);
        }
        self.mapfile_source_sync(&mut source);
        source.unstage_mirror(self);
        // Canonical final render: byte-identical to the shape the
        // slurp path stores for the same input.
        self.shell_state
            .env_vars
            .insert(name.to_string(), format_indexed_array_storage(entries));
        mark_env_name(&mut self.shell_state.env_vars, "__RUBASH_ARRAY_VARS", name);
        let _ = self.write_buffered_builtin_output(cmd, &[], stderr);
        Ok(Some(0))
    }

    /// `source.sync_offset()` plus the staged-text cursor publish:
    /// a pull over the FUNCTION_STDIN mirror reports its consumed
    /// byte boundary so the next reader of the same stage input
    /// resumes there (rubash#2779, mapfile.def:162-166 bounded
    /// pipe reads leaving the tail).
    pub(in crate::executor) fn mapfile_source_sync(&mut self, source: &mut MapfileRecordSource) {
        source.sync_offset();
        source.publish_staged(self);
    }

    /// Bind one record into the live array stores (typed cell + mirror)
    /// so a callback fired for a LATER record observes it. `entries` is
    /// the full post-insert entry set; `previous_max` is the largest
    /// index present before this insert — the mirror append fast path
    /// is only taken on a strict extension, exactly like the element
    /// assignment path (array_assignment_exec.rs).
    fn bind_mapfile_element_live(
        &mut self,
        name: &str,
        entries: &std::collections::BTreeMap<usize, String>,
        index: usize,
        value: &str,
        previous_max: Option<usize>,
    ) {
        sync_typed_indexed_element(
            &mut self.shell_state.variables,
            name,
            index as i64,
            value,
            entries,
        );
        let is_extension = previous_max.is_none_or(|max| index > max);
        if !is_extension
            || !append_indexed_mirror_segments(
                &mut self.shell_state.env_vars,
                name,
                [(index, value)],
            )
        {
            self.shell_state.env_vars.insert(
                name.to_string(),
                format_indexed_array_storage(entries.clone()),
            );
        }
    }

    /// Install `endpoint` as the read arm of `fd` for one mapfile
    /// callback invocation, returning what end_callback_share needs
    /// to restore (rubash#3660). The entry is written directly, not
    /// through open_input: open_input retires the outgoing endpoint,
    /// which would close a saved FileFd the restore must hand back
    /// live. The saved entry's write arm stays in place — only the
    /// read face is rebound to the mapfile stream.
    fn bind_mapfile_callback_stream(
        &mut self,
        fd: u32,
        endpoint: FdReadEndpoint,
    ) -> MapfileCallbackShare {
        let saved = self.fd_table.entries.get(&fd).cloned();
        let entry = crate::executor::fd_table::FdEntry {
            read: Some(endpoint),
            write: saved.as_ref().and_then(|entry| entry.write.clone()),
            closed: false,
            dynamic: saved.as_ref().is_some_and(|entry| entry.dynamic),
        };
        self.fd_table.entries.insert(fd, entry);
        MapfileCallbackShare::Bound { saved }
    }

    /// Restore the entry bind_mapfile_callback_stream saved (or the
    /// entry's absence) once a callback invocation ends.
    fn unbind_mapfile_callback_stream(
        &mut self,
        fd: u32,
        saved: Option<crate::executor::fd_table::FdEntry>,
    ) {
        match saved {
            Some(entry) => {
                self.fd_table.entries.insert(fd, entry);
            }
            None => {
                self.fd_table.entries.remove(&fd);
            }
        }
    }

    /// One fd's record source: real handles pull incrementally;
    /// text / process-substitution endpoints are already materialized.
    /// On a numbered descriptor the source SHARES the endpoint's own
    /// cell, so a callback reading that descriptor interleaves with
    /// the driver (rubash#3660); on fd 0 the endpoint is drained whole
    /// (as the slurp path drains it) into a record stream — mirrored
    /// for the callback driver — and the callbacks still fire between
    /// records.
    fn mapfile_endpoint_source(&mut self, fd: u32, mirror: bool) -> Option<MapfileRecordSource> {
        let endpoint = self.fd_table.read_endpoint(fd)?;
        match &endpoint {
            FdReadEndpoint::Text(stream) | FdReadEndpoint::ProcessSubstitution(stream)
                if fd != 0 =>
            {
                return Some(MapfileRecordSource::values_shared(stream.clone()));
            }
            FdReadEndpoint::Text(_) | FdReadEndpoint::ProcessSubstitution(_) => {
                let bytes = self.fd_table.read_all_bytes(fd)?;
                let text = String::from_utf8(bytes).unwrap_or_else(|error| {
                    String::from_utf8_lossy(&error.into_bytes()).into_owned()
                });
                return Some(if mirror {
                    MapfileRecordSource::values_mirrored(text, self)
                } else {
                    MapfileRecordSource::values(text)
                });
            }
            _ => {}
        }
        MapfileRecordSource::from_endpoint(&endpoint)
    }

    /// Resolve where the callback form reads its records from,
    /// mirroring mapfile_input_for_command's source order, but keeping
    /// real fds/files incremental (MapfileRecordPuller) instead of
    /// slurping them: only the already-materialized sources (command
    /// redirects staged for another fd, command string input, text /
    /// process-substitution endpoints) are drained into a record
    /// stream, and even those fire their callbacks between records.
    pub(in crate::executor) fn mapfile_record_source(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        for_callback: bool,
    ) -> Option<MapfileRecordSource> {
        if let Some(fd) = read_fd.filter(|fd| *fd != 0) {
            let staged_redirect = cmd.redirects.iter().any(|redirect| redirect.fd == Some(fd));
            if !staged_redirect {
                if let Some(source) = self.mapfile_endpoint_source(fd, false) {
                    return Some(source);
                }
            }
            return self
                .mapfile_input_for_command(cmd, read_fd)
                .map(MapfileRecordSource::values);
        }
        // fd 0 domain, in mapfile_input_for_command's order.
        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) == 0 {
                let target = self.expand_redirect_target(redirect);
                // rubash#3660: an fd-alias spelling (/dev/fd/N,
                // /dev/stdin, /proc/self/fd/N) names a descriptor in
                // the shell's own fd table — GNU's open of the magic
                // link serves THAT descriptor's stream (redir.c
                // do_redirections). Opening the spelling as a plain
                // filesystem path instead reads whatever real
                // descriptor the process happens to hold at that
                // number, a different stream whenever the table and
                // the OS disagree (an exec-bound procsub pipe left at
                // a high real fd, say). Resolve through the table
                // endpoint; with no endpoint there, fall through to
                // the string ladder, which owns the alias arms.
                if let Some(alias_fd) = super::execution_misc::dev_stdio_redirect_fd(&target) {
                    if let Some(source) = self.mapfile_endpoint_source(alias_fd, for_callback) {
                        return Some(source);
                    }
                } else if !target.starts_with("<(") && !is_closed_redirect_target(&target) {
                    let path = self.session_path(crate::executor::path::windows_operand_file_path(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                        &self.shell_state.env_vars,
                    ));
                    if let Ok(mut file) = std::fs::File::open(&path) {
                        let origin = std::io::Seek::stream_position(&mut file).unwrap_or(0);
                        return Some(MapfileRecordSource::Pull(MapfileRecordPuller {
                            source: MapfilePullSource::File { file, path },
                            buffer: Vec::new(),
                            eof: false,
                            taken: 0,
                            rewind: Some(origin),
                            next_fill_offset: 0,
                            home_endpoint: None,
                        }));
                    }
                    // Open failed: fall through — the string chain
                    // fails the same read and moves on, as the slurp
                    // path does.
                }
            }
        }
        // A command with no stdin staging of its own reads the fd-0
        // endpoint the shell currently holds (an `exec 0<file`
        // binding, a pipeline stage's pipe): when that endpoint is a
        // real handle, pull from it incrementally instead of
        // materializing it whole through the stdin-string snapshot
        // below — the snapshot drains the shared stream, so even a
        // bounded reader starves the next command on the same fd.
        if cmd.redirect_in.is_none()
            && cmd.heredoc.is_none()
            && cmd.here_string.is_none()
            && cmd.heredoc_redirects.is_empty()
            && matches!(
                self.fd_table.read_endpoint(0),
                Some(FdReadEndpoint::File(_) | FdReadEndpoint::CoprocStdout { .. })
            )
        {
            if let Some(source) = self.mapfile_endpoint_source(0, for_callback) {
                return Some(source);
            }
        }
        // rubash#2779 — when the command's fd 0 resolves to the staged
        // FUNCTION_STDIN mirror (a pipeline stage's brace-group/subshell
        // input, not a real handle), the slurp arm below drains the
        // shared remainder wholesale: stdin_string_for_command_mut
        // parks FUNCTION_STDIN_OFFSET at end, so even a bounded read
        // starves the next reader of the same stage input. GNU's
        // bounded read never over-consumes — a pipe switches to
        // unbuffered zgetline record reads (builtins/mapfile.def:162-166,
        // lseek ESPIPE). Pull records incrementally over the staged
        // bytes; the consumer's mapfile_source_sync publishes only the
        // consumed cursor back to FUNCTION_STDIN_OFFSET, leaving the
        // tail for the next reader of the shared fd.
        if cmd.heredoc.is_none()
            && cmd.here_string.is_none()
            && cmd.heredoc_redirects.is_empty()
            && self.function_stdin_is_command_source(cmd)
        {
            self.apply_comsub_stdin_writeback();
            if let Some(text) = self.function_stdin_remaining() {
                return Some(MapfileRecordSource::staged(text, self.stdin_cursor()));
            }
        }
        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
            return Some(if for_callback {
                MapfileRecordSource::values_mirrored(input, self)
            } else {
                MapfileRecordSource::values(input)
            });
        }
        if self.fd_table.is_open_for_read(0) {
            if let Some(source) = self.mapfile_endpoint_source(0, for_callback) {
                return Some(source);
            }
        }
        if self
            .shell_state
            .env_vars
            .get(INHERIT_PROCESS_STDIN)
            .map(String::as_str)
            == Some("1")
        {
            return Some(MapfileRecordSource::Pull(MapfileRecordPuller {
                source: MapfilePullSource::InheritedStdin,
                buffer: Vec::new(),
                eof: false,
                taken: 0,
                rewind: None,
                next_fill_offset: 0,
                home_endpoint: None,
            }));
        }
        None
    }
}

/// lib/sh/shquote.c sh_single_quote: wrap in single quotes, rendering
/// each embedded quote as '\''. (A copy of the helper in
/// builtins/complete.rs — the same duplication pattern as shell_quote
/// in builtins/set.rs and builtins/trap.rs.)
fn mapfile_single_quote(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('\'');
    for c in value.chars() {
        if c == '\'' {
            result.push_str("'\\''");
        } else {
            result.push(c);
        }
    }
    result.push('\'');
    result
}
