use super::*;
use crate::executor::markers::DATA_DOLLAR;
use crate::executor::redirection::{dup_bad_fd_name, dup_source_fd_open};

/// rubash#2309: the first construct in an unquoted heredoc body whose
/// expansion GNU's expansion layer cannot complete, classified by the
/// layer GNU assigns the failure to. A heredoc body is collected by the
/// delimiter scan and only then expanded as a word, so a pending
/// construct in the body is diagnosed by the EXPANSION layer: a
/// backquote that never closes fails its extraction in
/// expand_word_internal (subst.c:11587), and anything unterminated
/// inside a `$(` — its closer, or a quote within — fails the parse of
/// the extracted body (subst.c:1262 extract_command_subst hands the
/// body to parse_comsub). Constructs the expansion completes, and `$'`
/// text (literal in a heredoc body — quote processing does not run
/// there), are not failures.
pub(super) enum HeredocBodyFailure {
    /// Unterminated backquote: `bad substitution: no closing "`" in …`
    /// carrying the text from the opening backquote to the end of the
    /// body (subst.c:11587 reports string+t_index, the rest of the word).
    Backquote { text: String },
    /// Unterminated `$(`: parse_comsub EOF naming the innermost pending
    /// construct's closer at the given line.
    Comsub { close: char, line: usize },
}

/// End (byte length) of the backquote span opening at the start of
/// `text`, or None if it never closes. GNU delimits a backquote body
/// atomically (subst.c string_extract, SX_REQMATCH): a backslash quotes
/// the following character, so \` and \\ never close the span.
pub(super) fn heredoc_backquote_span_end(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (index, ch) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '`' => return Some(index + 1),
            _ => {}
        }
    }
    None
}

/// End (byte length) of the `$(` span opening at the start of `text`,
/// by the comsub collector's own discipline, or None if it never
/// closes.
fn heredoc_comsub_span_end(
    text: &str,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> Option<usize> {
    let mut iter = text[2..].chars().peekable();
    let (_, closed) =
        crate::executor::embedded_mutations::collect_command_substitution_source_ex(
            &mut iter, aliases,
        );
    if closed {
        Some(2 + (text[2..].len() - iter.clone().map(|c| c.len_utf8()).sum::<usize>()))
    } else {
        None
    }
}

/// End (byte length) of the double-quoted span opening at the start of
/// `text` (inside a `${...}` body, where quotes are real), or None if
/// it never closes. Nested substitutions are skipped as spans; a `}`
/// inside the quotes is literal text and cannot close the parameter.
fn heredoc_double_quote_span_end(
    text: &str,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> Option<usize> {
    let mut pos = 1usize;
    while pos < text.len() {
        let rest = &text[pos..];
        let Some(ch) = rest.chars().next() else {
            break;
        };
        match ch {
            '\\' => {
                pos += 1 + rest[1..].chars().next().map_or(0, |next| next.len_utf8());
            }
            '"' => return Some(pos + 1),
            '`' => pos += heredoc_backquote_span_end(rest)?,
            '$' if rest[1..].starts_with('(') => pos += heredoc_comsub_span_end(rest, aliases)?,
            '$' if rest[1..].starts_with('{') => pos += heredoc_parameter_span_end(rest, aliases)?,
            _ => pos += ch.len_utf8(),
        }
    }
    None
}

/// End (byte length) of the `${` span opening at the start of `text`,
/// or None if it never closes. Quotes and nested substitutions inside
/// the parameter text are skipped as spans so their bytes cannot close
/// the brace early (subst.c string_extract / parse_matched_pair walk
/// the same units).
pub(super) fn heredoc_parameter_span_end(
    text: &str,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> Option<usize> {
    let mut depth = 1usize;
    let mut pos = 2usize;
    while pos < text.len() {
        let rest = &text[pos..];
        let Some(ch) = rest.chars().next() else {
            break;
        };
        match ch {
            '\\' => {
                pos += 1 + rest[1..].chars().next().map_or(0, |next| next.len_utf8());
            }
            // Inside `${...}` a single quote is a real quote whose
            // content is literal (a backslash inside it quotes nothing).
            '\'' => match rest[1..].find('\'') {
                Some(offset) => pos += 1 + offset + 1,
                None => return None,
            },
            '"' => pos += heredoc_double_quote_span_end(rest, aliases)?,
            '`' => pos += heredoc_backquote_span_end(rest)?,
            '$' if rest[1..].starts_with('(') => pos += heredoc_comsub_span_end(rest, aliases)?,
            '$' if rest[1..].starts_with('{') => {
                depth += 1;
                pos += 2;
            }
            '}' => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    return Some(pos);
                }
            }
            _ => pos += ch.len_utf8(),
        }
    }
    None
}

pub(in crate::executor) fn prepare_unquoted_heredoc_expansion(body: &str) -> String {
    let mut output = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    let mut command_depth = 0usize;
    let mut single = false;
    let mut double = false;
    while let Some(ch) = chars.next() {
        if ch == '$' && !single && chars.peek() == Some(&'(') {
            chars.next();
            output.push('$');
            output.push('(');
            command_depth += 1;
            continue;
        }

        if command_depth > 0 {
            match ch {
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '(' if !single && !double => command_depth += 1,
                ')' if !single && !double => command_depth = command_depth.saturating_sub(1),
                _ => {}
            }
        }

        if ch != '\\' {
            output.push(ch);
            continue;
        }

        if command_depth > 0 && single {
            output.push('\\');
            continue;
        }

        let mut slash_count = 1usize;
        while chars.peek() == Some(&'\\') {
            chars.next();
            slash_count += 1;
        }

        if matches!(chars.peek(), Some('\n') | Some('\r')) {
            for _ in 0..(slash_count / 2) {
                output.push('\\');
            }
            if slash_count % 2 == 1 {
                if chars.peek() == Some(&'\r') {
                    chars.next();
                }
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            continue;
        }

        for _ in 0..(slash_count / 2) {
            output.push(crate::executor::markers::DATA_BACKSLASH);
        }
        if slash_count % 2 == 0 {
            continue;
        }

        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                output.push(DATA_DOLLAR);
            }
            Some('`') => {
                chars.next();
                output.push(crate::executor::markers::DATA_BACKTICK);
            }
            Some('\\') => unreachable!("backslash runs are consumed above"),
            _ => output.push('\\'),
        }
    }
    output
}

#[allow(dead_code)]
fn strip_heredoc_body(body: &str) -> String {
    strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(body)).to_string()
}

impl Executor {
    /// The compound's fd-0 `< file` source when it is a real stream
    /// object on disk — a regular file, a FIFO, or a character/block
    /// device: the sources whose kernel reads are an on-demand stream
    /// over one shared open file description, exactly GNU's
    /// shared-offset descriptor semantics (rubash#260; see
    /// with_command_input_redirects_inner). Everything else — process
    /// substitutions, /dev-fd aliases, /proc synthetic files,
    /// /dev/null, missing files, directories, `<>` read-write opens —
    /// returns None and keeps the FUNCTION_STDIN text-mirror transport.
    /// The distinction is load-bearing for FIFOs (rubash#1861): the
    /// mirror's fs::read_to_string (loop_redirect_input) reads a FIFO
    /// to EOF before the body runs — the bind stalls until the writer
    /// closes, the over-read bytes die with the mirror, and a later
    /// opener misses the writer entirely — while the FileFd endpoint
    /// reads byte-wise on demand (FdTable::read_file_bytes; only
    /// seekable disk files take the buffered + rewind path), so the
    /// stream is consumed exactly as GNU's unbuffered pipe reads are
    /// (read.def keeps pipes unbuffered for the same reason).
    fn compound_fd0_stream_file(&mut self, cmd: &CommandNode) -> Option<Rc<FileFd>> {
        if std::env::var_os("RB_721").is_some() {
            eprintln!(
                "[721] compound_stdin_open_failure redirect_in={:?} redirects={:?}",
                cmd.redirect_in
                    .as_deref()
                    .map(|r| format!("{} {:?}", r.target, r.kind)),
                cmd.redirects
                    .iter()
                    .map(|r| format!("{} {:?}", r.target, r.kind))
                    .collect::<Vec<_>>()
            );
        }
        let redirect = cmd.redirect_in.as_deref()?;
        if redirect.fd.unwrap_or(0) != 0 || redirect.fd_var.is_some() {
            return None;
        }
        if redirect.kind != crate::parser::RedirectKind::Input {
            return None;
        }
        if redirect.target.starts_with("<(") {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        if crate::executor::execution_misc::is_closed_redirect_target(&target)
            || crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_some()
        {
            return None;
        }
        // rubash#3815: on Unix /dev/null is an ordinary file open
        // (redir.c redir_open) — let it reach the stream-source
        // class below, which admits character devices, so the
        // compound's fd 0 binds a real descriptor instead of the
        // empty text mirror (children would otherwise see a
        // carrier, not /dev/null). Windows keeps declining it:
        // NUL is not a filesystem object there.
        #[cfg(not(unix))]
        if is_null_device(&target) {
            return None;
        }
        if crate::special_paths::synthetic_proc_content(&target).is_some() {
            return None;
        }
        if crate::special_paths::is_synthetic_link_path(&target) {
            return None;
        }
        // niubash#177: same operand resolution as open_input_redirect so
        // this regular-file probe agrees with the read that follows.
        let path = self.session_path(crate::executor::path::windows_operand_file_path(
            crate::executor::path::shell_path_to_windows(&target, &self.shell_state.env_vars),
            &self.shell_state.env_vars,
        ));
        // rubash#1903: a WinuxCmd fifo marker is a regular file on disk,
        // so the metadata class below admits it and FileFd::open_read
        // would bind a plain handle on the marker bytes — the body's
        // reads would consume the marker while the writer waits for a
        // rendezvous server that never exists (the #2014 CI hang's
        // compound face). The fd-0 bind performs GNU's single open
        // (redir.c do_redirection_internal) — for a marker that open
        // is the read side of the named-pipe rendezvous, and the slot
        // binds the live pipe handle.
        #[cfg(windows)]
        if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&path) {
            let file = crate::winuxcmd_fifo::open_winuxcmd_fifo_read(&path, &|| {
                crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
            })
            .ok()?;
            return Some(FileFd::from_file(file, path));
        }
        // rubash#3268: from a deleted cwd the joined spelling's
        // metadata and open both die at the dead component — when
        // the cwd anchor applies for the relative operand, the
        // classification comes from the anchor's fstatat and the
        // bind's one open from openat, so a stream source keeps the
        // live-descriptor bind (shared offset, FIFO rendezvous)
        // instead of dropping to the text mirror. A target the
        // anchor walk cannot stat keeps the plain decline — the
        // validation probe (compound_stdin_open_failure) owns its
        // diagnostic. The FileFd carries the joined path as its
        // name, like the plain arm below.
        #[cfg(unix)]
        if !target.is_empty() {
            let fs_operand = self.redirect_target_filesystem_path(&target);
            if fs_operand.is_relative() {
                if let Some(stat_result) = self.fstatat_via_cwd_anchor(&fs_operand) {
                    let is_stream = stat_result.is_ok_and(|stat| {
                        // Widened through u32: st_mode and the S_IF*
                        // constants disagree in width across libc
                        // targets (bionic/darwin).
                        let kind = u32::from(stat.st_mode) & u32::from(libc::S_IFMT);
                        kind == u32::from(libc::S_IFREG)
                            || kind == u32::from(libc::S_IFDIR)
                            || kind == u32::from(libc::S_IFIFO)
                            || kind == u32::from(libc::S_IFCHR)
                            || kind == u32::from(libc::S_IFBLK)
                    });
                    if !is_stream {
                        return None;
                    }
                    return self
                        .open_via_cwd_anchor(&fs_operand, libc::O_RDONLY, 0)
                        .and_then(|result| result.ok())
                        .map(|file| FileFd::from_file(file, path));
                }
            }
        }
        if !std::fs::metadata(&path)
            .map(|meta| Self::compound_fd0_stream_source(&meta))
            .unwrap_or(false)
        {
            return None;
        }
        FileFd::open_read(path).ok()
    }

    /// The descriptor-bindable source class for a compound's fd-0
    /// `< file` (see compound_fd0_stream_file): regular files plus —
    /// on unix — FIFOs and character/block devices, the filesystem
    /// objects that yield a live kernel stream from open(2). Windows
    /// has no filesystem FIFOs or device nodes of this kind, so the
    /// class is regular files only there.
    ///
    /// rubash#2101: directories join the class on every platform.
    /// GNU opens a directory for a compound's stdin exactly like a
    /// file (redir.c redir_open) and binds the descriptor; the body
    /// observes the read failure itself (the read builtin's EISDIR
    /// diagnostic, an external reader's own error). Excluding them
    /// dropped the binding to the text mirror, which swallowed the
    /// error at bind time — `{ cat; } < dir` exited 0 silently. The
    /// Windows open succeeds through the fd layer's directory retry
    /// (open_file_read's FILE_FLAG_BACKUP_SEMANTICS arm).
    fn compound_fd0_stream_source(meta: &std::fs::Metadata) -> bool {
        if meta.is_file() || meta.is_dir() {
            return true;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            let file_type = meta.file_type();
            file_type.is_fifo() || file_type.is_char_device() || file_type.is_block_device()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// GNU redir.c do_redirection_internal (redir.c:767-955) opens a
    /// compound command's fd-0 input redirection before the command runs;
    /// open failure aborts the compound with the diagnostic and status 1
    /// (rubash#137). Mirrors loop_redirect_input's target resolution:
    /// closed targets (`<&-`), process substitutions (`<(`), /dev/fd
    /// aliases, /proc synthetic files and append-creates never fail here.
    ///
    /// rubash#2024: the `<(`-shaped skip is recorded-span admission, not a
    /// raw-prefix blacklist — GNU records a process substitution only when
    /// the parser saw the `<(` unquoted (parse.y read_token_word; the
    /// executor-facing metadata is target_metadata.process_substitutions),
    /// and a QUOTED `"<(echo hi)"` target is a literal filename that
    /// redir.c:916 redir_open fails ENOENT:
    /// `<(echo hi): No such file or directory`, compound abandoned, body
    /// never runs. This probe IS the bind layer's literal-target error
    /// channel: without it, declining a quoted span's spawn in
    /// bind_command_fd0_input / loop_redirect_input falls through to the
    /// ambient stdin and the compound hangs instead of failing.
    pub(in crate::executor) fn compound_stdin_open_failure(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<String> {
        let redirect = cmd.redirect_in.as_deref()?;
        if redirect.fd.unwrap_or(0) != 0 {
            return None;
        }
        if redirect.target.starts_with("<(")
            && crate::executor::external_setup::redirect_target_span_is_recorded(redirect)
        {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        // rubash#4315: a failglob failure inside this input target
        // was already reported at expansion time (the `no match'
        // diagnostic); the probe open below would report the same
        // word a second time (`zzz*: No such file or directory'), so
        // decline it here — the fd-0 bind raises the recorded
        // verdict instead (see bind_command_fd0_input).
        if self.shell_state.redirect_failglob_error.get() {
            return None;
        }
        // rubash#4303: an arithmetic error inside this input target
        // was already reported at expansion time (see
        // redirect_target_arithmetic_error); the failure string
        // below would be a second diagnostic for the same word, so
        // decline it here — the fd-0 bind raises the recorded
        // verdict instead (see bind_command_fd0_input).
        if self.redirect_target_arithmetic_error(redirect).is_some() {
            return None;
        }
        if crate::executor::execution_misc::is_closed_redirect_target(&target) {
            return None;
        }
        // rubash#2124: a /dev/tcp|udp target is not a filesystem
        // object — the plain File::open probe below reports it
        // ENOENT, which is spurious. The compound bind
        // (bind_command_fd0_input) connects the net target and owns
        // its outcome, success or failure, like GNU redir.c
        // do_redirections.
        if crate::special_paths::is_net_redirect_target(&target) {
            return None;
        }
        if let Some(source) = crate::executor::execution_misc::dev_stdio_redirect_fd(&target) {
            // rubash#721: `/dev/fd/N` names descriptor N. GNU's open of the
            // alias fails ENOENT when N is closed (redir.c
            // redirection_error over the dangling /proc/self/fd magic
            // symlink), and the compound is abandoned with that diagnostic.
            // Treating every alias as available staged an empty mirror, so
            // `while read ... done < /dev/fd/6` ran zero iterations and
            // reported 0.
            //
            // This must run BEFORE the `&N` probe below:
            // redirect_target_fd_and_move falls back to dev_stdio_redirect_fd
            // for a word without `&`, so it answers Some for `/dev/fd/N` too
            // and would short-circuit this check.
            if !crate::executor::redirection::dup_source_fd_open(
                &self.fd_table,
                source,
                &std::collections::HashMap::new(),
            ) {
                return Some(format!(
                    "{}{target}: No such file or directory",
                    self.compound_redirect_error_prefix(cmd)
                ));
            }
            return None;
        }
        // `<&N` / `<&N-` dups are descriptor operations, not path opens —
        // their source validity is enforced by validate_builtin_dup_source
        // (builtins) and open_compound_numbered_input_redirects's dup_entry
        // (compounds); probing "&N" as a file here would fail every dup
        // form with a bogus ENOENT (rubash#575: `exec cat <&0` inside a
        // command substitution must run, not abort).
        if crate::executor::execution_misc::redirect_target_fd_and_move(&target).is_some() {
            return None;
        }
        if redirect.append {
            return None;
        }
        if crate::special_paths::synthetic_proc_content(&target).is_some() {
            return None;
        }
        if crate::special_paths::is_synthetic_link_path(&target) {
            return None;
        }
        // An empty expanded target is a literal name no file can match:
        // GNU redir_open (redir.c:916) opens it and fails ENOENT — the
        // outcome the simple-command face already reports (`echo hi < ""`
        // → `: No such file or directory`). The session-path conversion
        // below would instead resolve "" to the session directory, the
        // probe open would succeed, and the compound would silently fall
        // back to the ambient stdin — the failure the rubash#2024 nounset
        // pin guards (`done < "$NOPE"` with NOPE unbound expands to "").
        // Here-strings and heredocs carry their payload AS the target,
        // so only the path-open kinds (Input / ReadWrite) take this arm.
        if target.is_empty()
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
            )
        {
            return Some(format!(
                "{}{}",
                self.compound_redirect_error_prefix(cmd),
                crate::posix_errors::path_error(
                    &target,
                    std::io::Error::new(std::io::ErrorKind::NotFound, "No such file or directory",),
                )
            ));
        }
        // niubash#177: same operand resolution as open_input_redirect —
        // a virtual-root input operand may exist only under its `.exe`
        // spelling on disk.
        let path = self.session_path(crate::executor::path::windows_operand_file_path(
            crate::executor::path::shell_path_to_windows(&target, &self.shell_state.env_vars),
            &self.shell_state.env_vars,
        ));
        // `<> word` (r_input_output) opens O_RDWR|O_CREAT (make_cmd.c:682),
        // so a missing name is CREATED by the open and never fails here
        // (rubash#264); a genuine open error (bad directory, permission)
        // still aborts the compound.
        // rubash#1820: the plain-input probe must not open a FIFO — the
        // throwaway O_RDONLY open consumes the rendezvous pairing the
        // real acquisition (the FUNCTION_STDIN slurp, or a live fd-0
        // bind) needs, and blocks until a writer appears in its own
        // right. An existing FIFO validates through access(2) instead
        // (probe_input_redirect_gate), with the same errno surface.
        // rubash#3268: from a deleted cwd the joined spelling is dead
        // by construction — when the cwd anchor applies, its verdict
        // replaces every joined-path probe below (see
        // Executor::anchored_redirect_probe); the empty-target arm
        // above already returned, so the anchor's empty-word guard is
        // never what decides here.
        let probe_error = if let Some(verdict) = self.anchored_redirect_probe(
            &target,
            redirect.kind == crate::parser::RedirectKind::ReadWrite,
        ) {
            verdict.err()
        } else if redirect.kind == crate::parser::RedirectKind::ReadWrite {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .open(&path)
                .err()
        } else {
            // rubash#3777: validate with the same opener the bind uses
            // (probe_input_redirect_gate, FILE_FLAG_BACKUP_SEMANTICS
            // retry) — a bare File::open refuses a directory with EACCES
            // and the compound is abandoned before its reader ever runs.
            // The gate owns the FIFO carve-out (rubash#1820: access(2)
            // validation, no rendezvous consumed), so no separate FIFO
            // arm is needed here.
            crate::executor::shell_options::probe_input_redirect_gate(&path).err()
        };
        match probe_error {
            None => None,
            // rubash#2024: path_error shapes the GNU redirection failure
            // text (`<target>: <strerror>`) and maps the
            // ERROR_INVALID_NAME a `<`/`>`-bearing literal target
            // (`"<(echo hi)"`) provokes on Windows to GNU's ENOENT —
            // redirection_error (redir.c:135) prints the strerror text.
            Some(error) => Some(format!(
                "{}{}",
                self.compound_redirect_error_prefix(cmd),
                crate::posix_errors::path_error(&target, error)
            )),
        }
    }
}

impl Executor {
    /// Bind ONLY the numbered (>2) input and output redirects of `cmd` on
    /// the fd table for `body`'s duration — the narrow subset of
    /// with_command_input_redirects that a function-definition redirect
    /// list needs (GNU execute_cmd.c:854 applies tc->redirects when the
    /// stored body command runs). The full wrapper is wrong here: its
    /// fd-0/FUNCTION_STDIN text-channel bookkeeping belongs to compounds
    /// with stdin redirects, and saving/restoring it around a function
    /// body corrupted the driver's pending-stdin state.
    pub(in crate::executor) fn with_numbered_fd_bindings<T: Default>(
        &mut self,
        cmd: &CommandNode,
        body: impl FnOnce(&mut Executor) -> Result<T, ExecuteError>,
    ) -> Result<T, ExecuteError> {
        // Same preflight-first discipline as with_command_input_redirects:
        // the walk is pure, and the abandonment it triggers must not race
        // half-applied binds.
        if let Some((index, name, cannot_duplicate, is_undo_save_emfile)) =
            self.compound_dup_bad_fd(cmd)
        {
            return self.abandon_compound_for_dup_bad_fd(
                cmd,
                index,
                &name,
                cannot_duplicate,
                is_undo_save_emfile,
            );
        }
        let saved_numbered = self.open_compound_numbered_input_redirects(cmd)?;
        let saved_output = self.open_compound_output_redirects(cmd)?;
        // rubash#1867: the numbered heredoc/herestring entries stage
        // through the same wrap as every other compound — a definition
        // carrying `3<<<word` binds the text for the body's duration.
        let result = self.with_loop_fd_heredocs(cmd, body);
        self.restore_compound_output_redirects(saved_output);
        self.restore_compound_numbered_input_redirects(saved_numbered);
        result
    }

    /// rubash#1867: bind a function CALL's numbered input redirections
    /// and heredoc/herestring entries for the body's duration (GNU
    /// execute_cmd.c:5606 do_redirections over the call, undone at
    /// return). The call machinery already covers fd 0
    /// (function_call_stdin) and the outputs
    /// (with_compound_output_redirects); the numbered inputs were
    /// never opened at all, so `f 3<file` / `f 3<<<word` left the body
    /// reading a bad fd.
    pub(crate) fn with_call_numbered_input_redirects<T>(
        &mut self,
        cmd: &CommandNode,
        body: impl FnOnce(&mut Executor) -> Result<T, ExecuteError>,
    ) -> Result<T, ExecuteError> {
        let saved_numbered = self.open_compound_numbered_input_redirects(cmd)?;
        let result = self.with_loop_fd_heredocs(cmd, body);
        self.restore_compound_numbered_input_redirects(saved_numbered);
        result
    }

    /// GNU redir.c:1169-1171 (`else if (dup2 (redir_fd, redirector) < 0)
    /// return (errno)`) with redir.c:149-176 redirection_error: a dup whose
    /// source fd is not open fails EBADF, reports `<fd>: Bad file
    /// descriptor`, and ABANDONS the compound without running the body —
    /// the element's status is 1 (WSL 5.3.0 probe: `{ printf X >&2; } 2>&3
    /// 3>&1 | cat` prints the diagnostic once, the pipe stays empty,
    /// PIPESTATUS[0] = 1). The open walks themselves
    /// (open_compound_numbered_input_redirects /
    /// open_compound_output_redirects_inner → fd_table dup) cannot express
    /// the abandonment, so the callers preflight the list
    /// (`compound_dup_bad_fd`) and route the failure here. The diagnostic
    /// goes through the fd 2 binding only the redirects BEFORE the failing
    /// dup installed (`{ :; } 2>/dev/null 2>&3` is silent), because
    /// do_redirections stops at the failing step. `cannot_duplicate` is
    /// the move-undo verdict compound_dup_bad_fd computed (rubash#4028):
    /// on an RX_UNDOABLE compound walk whose move redirector was open,
    /// redir.c:1171-1175's source-close save fails first and sys_errors
    /// `redirection error: cannot duplicate fd` ahead of the
    /// `N: Bad file descriptor` line.
    ///
    /// rubash#4043: `is_undo_save_emfile` is the saturation verdict the
    /// gate's `try_fd_walk_register_saves` computed — GNU's
    /// add_undo_redirect (redir.c:1303-1315) failed every candidate slot
    /// (fdbase+1 / SHELL_FD_BASE / 0) so the save `fcntl(F_DUPFD)` ran
    /// out of descriptors; the undo save's sys_error (redir.c:1310) then
    /// prints `redirection error: cannot duplicate fd: Too many open
    /// files` and the entry's own redirection_error (redir.c:149-158)
    /// prints `<target>: Too many open files` (errno EMFILE, not EBADF).
    pub(in crate::executor) fn abandon_compound_for_dup_bad_fd<T: Default>(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        name: &str,
        cannot_duplicate: bool,
        is_undo_save_emfile: bool,
    ) -> Result<T, ExecuteError> {
        let mut stderr = Vec::new();
        let prefix = self.compound_redirect_error_prefix(cmd);
        if is_undo_save_emfile {
            writeln!(
                stderr,
                "{}redirection error: cannot duplicate fd: Too many open files",
                self.script_name_prefix()
            )?;
            writeln!(stderr, "{}{name}: Too many open files", prefix)?;
        } else {
            if cannot_duplicate {
                writeln!(
                    stderr,
                    "{}redirection error: cannot duplicate fd: Bad file descriptor",
                    self.script_name_prefix()
                )?;
            }
            writeln!(stderr, "{}{name}: Bad file descriptor", prefix)?;
        }
        let mut prefix_cmd = cmd.clone();
        prefix_cmd.redirects.truncate(index);
        let _ = self.write_redirect_diagnostic_routed_with_prefix(&prefix_cmd, &stderr, &prefix)?;
        self.exit_code = 1;
        // The compound command is terminated without running: its result is
        // the default (the same shape as the stdin open failure path in
        // with_command_input_redirects_inner).
        Ok(T::default())
    }

    /// Ordered preflight of a compound's dup redirects — both sides in ONE
    /// left-to-right walk, because GNU do_redirections applies the list in
    /// order and stops at the first failing step (redir.c:255-260): the
    /// first `M>&N`/`M<&N` (or `M>&N-`/`M<&N-` move) whose source fd N is
    /// not open — judged with the same opened/closed tracking as the
    /// simple-command preflight
    /// (`command_output_redirect_fails_with_preopened` /
    /// `dup_source_fd_open`) — returns `(index, diagnostic name)`. Pure:
    /// opens nothing, dups nothing.
    ///
    /// rubash#2030 (input side): a compound-level `<&N` whose source is
    /// unbound used to dup silently (`let _ = dup_input`) and the level
    /// fell back to the ambient descriptor — `{ while read x; …; done
    /// <&3; }` read the pipeline's stdin instead of dying. GNU redir.c
    /// do_redirection_internal (case r_duplicating_input, redir.c:1179
    /// `dup2 (redir_fd, redirector) < 0 → return (errno)`) fails EBADF and
    /// redirection_error (redir.c:149-158) names the SOURCE fd — WSL 5.3
    /// probe: `done <&3` and `done 5<&3` with fd 3 closed both print
    /// `3: Bad file descriptor`, the loop never runs, status 1.
    pub(in crate::executor) fn compound_dup_bad_fd(
        &self,
        cmd: &CommandNode,
    ) -> Option<(usize, String, bool, bool)> {
        let mut opened: HashMap<u32, bool> = HashMap::new();
        // rubash#4028: whether this compound's redirect list is applied
        // with GNU's RX_UNDOABLE saves — the only walks where
        // add_undo_redirect (redir.c:1296) runs and a move's
        // source-close save can sys_error `cannot duplicate fd`
        // (redir.c:1171-1175). rubash#4046: one shared verdict with the
        // simple-command output walk — Executor::move_walk_is_undoable.
        // A `( )` subshell head's own list is the fork child's RX_ACTIVE
        // pass (execute_cmd.c:1761), a respawned async payload root
        // (faces 1/4) replays that same child face, and the commands
        // INSIDE a respawned `( ... ) &` / procsub body (faces 2/3)
        // walk undoable exactly like the parent shell
        // (execute_cmd.c:854/4268/5606).
        let undoable_walk = self.move_walk_is_undoable(cmd);
        // rubash#3991: the undo saves a fixed entry earns are real
        // descriptors in GNU's walk (see fd_walk_register_saves), so
        // a dup naming a save slot is not a bad-fd dup. Mirror the
        // walk in the shared space and fold each entry's saves into
        // `opened` as the walk passes it — deferred by one entry,
        // like the gate in reject_invalid_redirects: an entry's own
        // dup check never sees its own saves, every later entry
        // sees them all.
        let mut walk_space = crate::executor::trap_exec::FdWalkSpace::new();
        let mut walk_occupied: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut prev_fixed: Option<(usize, &Redirect)> = None;
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            if let Some((prev_index, prev)) = prev_fixed.take() {
                let saves = if undoable_walk {
                    let Some(saves) =
                        self.try_fd_walk_register_saves(&mut walk_space, prev, &walk_occupied)
                    else {
                        let prev_target = self.expand_redirect_target(prev);
                        let err_name = self.undo_save_error_target_name(prev, &prev_target);
                        return Some((prev_index, err_name, false, true));
                    };
                    saves
                } else {
                    self.fd_walk_register_saves(&mut walk_space, prev, &walk_occupied)
                };
                for (slot, _source) in saves {
                    walk_occupied.insert(slot);
                    opened.insert(slot, true);
                }
                self.fd_walk_record_fixed_entry(&mut walk_space, prev);
            }
            if redirect.fd_var.is_some() {
                continue;
            }
            if let Some(fd) = redirect.fd {
                walk_occupied.insert(fd);
            }
            prev_fixed = Some((index, redirect));
            let fd = match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => redirect.fd.unwrap_or(1),
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => 1,
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::ReadWrite
                | crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString => redirect.fd.unwrap_or(0),
                crate::parser::RedirectKind::Unknown => continue,
            };
            let target = self.expand_redirect_target(redirect);
            match redirect.kind {
                crate::parser::RedirectKind::CloseOutput
                | crate::parser::RedirectKind::CloseInput => {
                    opened.insert(fd, false);
                }
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    if is_closed_redirect_target(&target) {
                        opened.insert(fd, false);
                        continue;
                    }
                    // The raw word keeps its trailing dash:
                    // dup_bad_fd_name reads move-ness off it
                    // (make_cmd.c:704-716), the same signal the
                    // simple-command gate uses — and so does the
                    // move verdict here: a dash the expansion alone
                    // produced is not a move.
                    let raw_word = redirect.target_metadata.raw.trim_start_matches('&');
                    if let Some((source_fd, expanded_move)) = redirect_target_fd_and_move(&target) {
                        let move_source = expanded_move && raw_word.ends_with('-');
                        // Self-dup/self-move is a no-op that succeeds even
                        // for a closed fd (redir.c `redir_fd !=
                        // redirector` guard; rubash#1236) and leaves the
                        // opened bookkeeping unchanged.
                        if source_fd == fd {
                            continue;
                        }
                        if !dup_source_fd_open(&self.fd_table, source_fd, &opened) {
                            // redir.c:1171-1175: the move's source-close
                            // undo save — whose failed fcntl prints
                            // `cannot duplicate fd` — runs only on an
                            // RX_UNDOABLE walk whose redirector is open
                            // at this position.
                            let cannot_duplicate = move_source
                                && undoable_walk
                                && dup_source_fd_open(&self.fd_table, fd, &opened);
                            return Some((
                                index,
                                dup_bad_fd_name(raw_word, fd, source_fd),
                                cannot_duplicate,
                                false,
                            ));
                        }
                        let open = dup_source_fd_open(&self.fd_table, source_fd, &opened);
                        opened.insert(fd, open);
                        continue;
                    }
                    // `>&word` / `1>&word` (r_err_and_out) opens the word —
                    // the open walk reports its failures.
                    opened.insert(fd, true);
                }
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    opened.insert(1, true);
                    opened.insert(2, true);
                }
                // Output | Append | ClobberOutput: a file open binds its
                // redirector; an fd-alias name (/dev/fd/N) dups the alias.
                // Input | ReadWrite | HereDoc | HereString: the same — a
                // file/alias open or staged stdin-body text binds the
                // redirector (the open walk reports its own failures), so
                // it counts as open for a later dup's source check.
                _ => {
                    if is_closed_redirect_target(&target) {
                        opened.insert(fd, false);
                    } else if let Some(source) =
                        crate::executor::execution_misc::dev_stdio_redirect_fd(&target)
                    {
                        let open = dup_source_fd_open(&self.fd_table, source, &opened);
                        opened.insert(fd, open);
                    } else {
                        opened.insert(fd, true);
                    }
                }
            }
        }
        if undoable_walk {
            if let Some((prev_index, prev)) = prev_fixed.take() {
                if self
                    .try_fd_walk_register_saves(&mut walk_space, prev, &walk_occupied)
                    .is_none()
                {
                    let prev_target = self.expand_redirect_target(prev);
                    let err_name = self.undo_save_error_target_name(prev, &prev_target);
                    return Some((prev_index, err_name, false, true));
                }
            }
        }
        None
    }
}
