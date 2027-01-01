use super::*;
use crate::executor::markers::DATA_DOLLAR;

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
    let (_, closed) = crate::executor::embedded_mutations::collect_command_substitution_source_ex(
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
            '\'' => {
                let offset = rest[1..].find('\'')?;
                pos += 1 + offset + 1
            }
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

/// The index after the backquote that closes the span opening at `open`.
fn backquote_span_close(chars: &[char], open: usize) -> Option<usize> {
    let mut index = open + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '`' => return Some(index + 1),
            _ => {}
        }
        index += 1;
    }
    None
}

/// The index after the `)` that closes the command substitution whose `(`
/// is at `open`. The collector gets a growing window of the body, so the
/// cost follows the length of the substitution and not what follows it.
fn comsub_span_close(chars: &[char], open: usize) -> Option<usize> {
    let aliases = std::collections::HashMap::new();
    let mut size = 64;
    loop {
        let end = chars.len().min(open + 1 + size);
        let window: String = chars[open + 1..end].iter().collect();
        let mut rest = window.chars().peekable();
        let (_, closed) =
            crate::executor::embedded_mutations::collect_command_substitution_source_ex(
                &mut rest, &aliases,
            );
        if closed {
            return Some(end - rest.count());
        }
        if end == chars.len() {
            return None;
        }
        size *= 4;
    }
}

/// Append a `$( )` or backquote span of an unquoted body to `output`
/// untouched but for `\<newline>` pairs, which GNU removes while reading
/// the lines (parse.y read_a_line).
fn push_substitution_span(output: &mut String, span: &[char]) {
    let mut chars = span.iter().copied();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match chars.next() {
            Some('\n') => {}
            Some(next) => {
                output.push(ch);
                output.push(next);
            }
            None => output.push(ch),
        }
    }
}

/// GNU expands an unquoted body with Q_HERE_DOCUMENT, where a backslash
/// quotes `$`, `` ` `` and `\` (subst.c expand_word_internal). The text of a
/// command substitution is not part of that pass: it is extracted whole and
/// parsed as its own command (backquotes after subst.c de_backslash).
pub(in crate::executor) fn prepare_unquoted_heredoc_expansion(body: &str) -> String {
    // Only backslashes are rewritten.
    if !body.contains('\\') {
        return body.to_string();
    }
    let mut output = String::with_capacity(body.len());
    let text: Vec<char> = body.chars().collect();
    let mut index = 0usize;
    // After one unterminated span, every later one of its kind would scan to
    // the end again.
    let mut unterminated_backquote = false;
    let mut unterminated_comsub = false;
    while index < text.len() {
        let ch = text[index];
        index += 1;

        if ch == '`' && !unterminated_backquote {
            match backquote_span_close(&text, index - 1) {
                Some(close) => {
                    push_substitution_span(&mut output, &text[index - 1..close]);
                    index = close;
                    continue;
                }
                None => unterminated_backquote = true,
            }
        }
        if ch == '$' {
            match text.get(index) {
                // `$$` is a parameter; a `(` after it is literal text.
                Some('$') => {
                    output.push_str("$$");
                    index += 1;
                    continue;
                }
                // `$((` is arithmetic, whose text the body's rules apply to.
                Some('(') if !unterminated_comsub && text.get(index + 1) != Some(&'(') => {
                    match comsub_span_close(&text, index) {
                        Some(close) => {
                            push_substitution_span(&mut output, &text[index - 1..close]);
                            index = close;
                            continue;
                        }
                        None => unterminated_comsub = true,
                    }
                }
                _ => {}
            }
        }

        if ch != '\\' {
            output.push(ch);
            continue;
        }

        let mut slash_count = 1usize;
        while text.get(index) == Some(&'\\') {
            index += 1;
            slash_count += 1;
        }

        if matches!(text.get(index), Some('\n') | Some('\r')) {
            for _ in 0..(slash_count / 2) {
                output.push('\\');
            }
            if slash_count % 2 == 1 {
                if text.get(index) == Some(&'\r') {
                    index += 1;
                }
                if text.get(index) == Some(&'\n') {
                    index += 1;
                }
            }
            continue;
        }

        for _ in 0..(slash_count / 2) {
            output.push(crate::executor::markers::DATA_BACKSLASH);
        }
        if slash_count.is_multiple_of(2) {
            continue;
        }

        match text.get(index).copied() {
            Some('$') => {
                index += 1;
                output.push(DATA_DOLLAR);
            }
            Some('`') => {
                index += 1;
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
    pub(super) fn compound_fd0_stream_file(&mut self, cmd: &CommandNode) -> Option<Rc<FileFd>> {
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
        // clippy::useless_conversion: the stat widenings below are
        // load-bearing on bionic/darwin where the raw types are
        // narrower than u32.
        #[allow(clippy::useless_conversion)]
        if !target.is_empty() {
            let fs_operand = self.redirect_target_filesystem_path(&target);
            if fs_operand.is_relative() {
                if let Some(stat_result) = self.fstatat_via_cwd_anchor(&fs_operand) {
                    let is_stream = stat_result.is_ok_and(|stat| {
                        // Widened through u32: st_mode and the S_IF*
                        // constants disagree in width across libc
                        // targets (bionic/darwin).
                        #[allow(clippy::useless_conversion)]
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            let file_type = meta.file_type();
            if file_type.is_fifo() || file_type.is_char_device() || file_type.is_block_device() {
                return true;
            }
        }
        meta.is_file() || meta.is_dir()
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
                .truncate(false)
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
        probe_error.map(|error| {
            format!(
                "{}{}",
                self.compound_redirect_error_prefix(cmd),
                crate::posix_errors::path_error(&target, error)
            )
        })
    }
}
