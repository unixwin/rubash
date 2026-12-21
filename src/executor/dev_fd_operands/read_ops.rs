use super::*;

impl Executor {
    /// Resolve a `/dev/fd/N`-family operand the way command `cmd` would see
    /// descriptor `fd`: GNU applies the command's own redirections first
    /// (redir.c do_redirections — the descriptor space the child opens
    /// `/dev/fd/N` in already has them), so `cat /dev/fd/3 3<<<x` reads the
    /// here-string bound to fd 3. Unnumbered redirects (`<`, `>`,
    /// `<<<`) land in `cmd.redirects` with `fd: None` (the kind's default
    /// descriptor) and `2>` lives only in `redirect_err`, so the lookup
    /// consults both stores. Numbered `N<file`/`N<&M` chains resolve
    /// likewise before falling back to the shell fd table.
    pub(in crate::executor) fn dev_fd_operand_bytes_for_command(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
    ) -> Option<DevFdOperandRead> {
        if let Some(input) = self.external_fd_heredoc_input(cmd, fd) {
            // The stored body may still carry the STORAGE_WORD_PREFIX
            // quoting marker; fd bytes are the dequoted content.
            let input = input
                .strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                .unwrap_or(&input);
            return Some(DevFdOperandRead {
                bytes: crate::executor::substitution_metadata::shell_text_to_raw_bytes(input),
                stdout_file: false,
            });
        }
        let stdout_target = self.command_stdout_file_target(cmd);
        let mut fd = fd;
        let mut seen = vec![fd];
        while let Some(redirect) = command_redirect_for_fd(cmd, fd) {
            // The last redirect bound to this descriptor wins
            // (do_redirections runs them left to right).
            match redirect.kind {
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(redirect);
                    let source = redirect_target_fd(&target)?;
                    if seen.contains(&source) {
                        return None;
                    }
                    seen.push(source);
                    fd = source;
                }
                crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::CloseOutput => return None,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    if fd == 0 {
                        // fd-0 here-strings/heredocs live in here_string/
                        // heredoc/heredoc_redirects (fd=None), not under
                        // Some(0) — resolve through the same last-wins
                        // stdin resolver the fd-0 binding itself uses
                        // (it appends the `<<<` newline, shell-input-file).
                        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
                            return Some(DevFdOperandRead {
                                bytes: input.into_bytes(),
                                stdout_file: false,
                            });
                        }
                    }
                    break;
                }
                _ => {
                    // Input/Output/Append/ReadWrite and friends all leave fd
                    // bound to the target file — GNU's /dev/fd/N symlink
                    // reopens that file, so read it.
                    let target = self.expand_redirect_target(redirect);
                    if let Some(source) = redirect_target_fd(&target) {
                        // `2>&1`-style dup words stored under a file kind.
                        if seen.contains(&source) {
                            return None;
                        }
                        seen.push(source);
                        fd = source;
                        continue;
                    }
                    if is_closed_redirect_target(&target) {
                        return None;
                    }
                    let path =
                        crate::executor::shell_path_to_windows(&target, &self.shell_state.env_vars);
                    let stdout_file = stdout_target
                        .as_deref()
                        .is_some_and(|out| out == path.as_path());
                    return Some(DevFdOperandRead {
                        bytes: match std::fs::read(&path) {
                            Ok(bytes) => bytes,
                            // An output redirect has already created (or
                            // would create) its target — GNU reads an empty
                            // file rather than failing the lookup.
                            Err(_) if !redirect_input_kind(&redirect.kind) => Vec::new(),
                            Err(_) => return None,
                        },
                        stdout_file,
                    });
                }
            }
        }
        let bytes = self.dev_fd_operand_bytes(fd)?;
        // fd-table fallback: the operand lands on fd 1's File endpoint when
        // the descriptor space binds fd 1 there (e.g. `exec >file`).
        let stdout_file = stdout_target.is_some() && fd == 1;
        Some(DevFdOperandRead { bytes, stdout_file })
    }

    /// The file path the command's own redirections bind fd 1 to, or the
    /// fd table's fd-1 File endpoint when the command does not redirect
    /// stdout itself — GNU cat.c's "input file is output file" check needs
    /// it to compare an fd operand's resolved file against stdout.
    fn command_stdout_file_target(&mut self, cmd: &CommandNode) -> Option<PathBuf> {
        let mut fd = 1u32;
        let mut seen = vec![fd];
        while let Some(redirect) = command_redirect_for_fd(cmd, fd) {
            match redirect.kind {
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(redirect);
                    let source = redirect_target_fd(&target)?;
                    if seen.contains(&source) {
                        return None;
                    }
                    seen.push(source);
                    fd = source;
                }
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    return None
                }
                _ => {
                    let target = self.expand_redirect_target(redirect);
                    if let Some(source) = redirect_target_fd(&target) {
                        if seen.contains(&source) {
                            return None;
                        }
                        seen.push(source);
                        fd = source;
                        continue;
                    }
                    if is_closed_redirect_target(&target) {
                        return None;
                    }
                    return Some(crate::executor::shell_path_to_windows(
                        &target,
                        &self.shell_state.env_vars,
                    ));
                }
            }
        }
        match self.fd_table.write_endpoint(fd)? {
            FdWriteEndpoint::File(file) => Some(file.path.clone()),
            // An inherited stdout/stderr bound to a disk file is still the
            // output FILE for cat.c's same-inode check — resolve the OS
            // handle's path so `niu ... >> seeded` reports like GNU.
            FdWriteEndpoint::Stdout => crate::fd::disk_file_path(crate::fd::process_std_handle(1)),
            FdWriteEndpoint::Stderr => crate::fd::disk_file_path(crate::fd::process_std_handle(2)),
            _ => None,
        }
    }

    /// Whether a plain path operand names the file the command's fd 1
    /// writes to — GNU cat.c's "input file is output file" judgment
    /// for the plain-operand serves of the emulated cat (rubash#4175).
    /// The /dev/fd face above judges by binding (the operand IS a
    /// descriptor); a plain operand needs the filesystem judgment
    /// cat.c makes with fstat — device+inode identity, which also
    /// catches the `./out`, symlink and hard-link spellings of the
    /// target. The target comes from command_stdout_file_target, so
    /// an exec-persisted stdout (`exec >file`, the fd-table fallback)
    /// is covered exactly like a command-level redirect. The operand
    /// must be a non-empty regular file: GNU serves an empty target
    /// silently (the same carve-out the /dev/fd face encodes as
    /// `!read.bytes.is_empty()`), a missing operand keeps its ENOENT
    /// face, and a directory keeps its EISDIR face.
    pub(in crate::executor) fn cat_operand_is_output_file(
        &mut self,
        cmd: &CommandNode,
        operand_path: &Path,
    ) -> bool {
        let Ok(operand_meta) = std::fs::metadata(operand_path) else {
            return false;
        };
        if !operand_meta.is_file() || operand_meta.len() == 0 {
            return false;
        }
        let Some(target) = self.command_stdout_file_target(cmd) else {
            return false;
        };
        paths_name_same_file(operand_path, &target)
    }

    /// Read a `/dev/fd/N`-family operand for an in-process file builtin
    /// (emulated cat/sed have no child descriptor table). For stream
    /// endpoints GNU hands the child a dup of the descriptor, so the
    /// in-process equivalent is the fd endpoint's remaining bytes,
    /// consuming the shared offset; a regular-file endpoint is the
    /// exception — the operand open re-opens it fresh (rubash#2256),
    /// served whole from offset 0 by the fs::read branch below, and
    /// the descriptor's own offset does not move.
    /// `None` for an unbound or write-only-pipe fd — callers report ENOENT.
    /// rubash#1952: the live File endpoint a `/dev/fd/N` operand
    /// names, when the command does not rebind that descriptor
    /// itself — a streaming consumer (the in-process cat) copies it
    /// chunk-wise as bytes arrive instead of draining it whole (GNU
    /// cat.c reads the dup'd descriptor in a byte-copy loop).
    /// Buffered endpoints and command-rebound descriptors keep the
    /// byte serve (dev_fd_operand_bytes_for_command), which stays
    /// authoritative for them.
    pub(in crate::executor) fn dev_fd_operand_live_file(
        &self,
        cmd: &CommandNode,
        fd: u32,
    ) -> Option<Rc<FileFd>> {
        if command_redirect_for_fd(cmd, fd).is_some() {
            return None;
        }
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => {
                // rubash#2256: a regular-file endpoint streams from a
                // FRESH open (offset 0) and its own offset does not
                // move; other file endpoints (pipes) keep the live
                // endpoint itself.
                if file.reopens_fresh() {
                    if let Ok(fresh) = FileFd::open_read(file.path.clone()) {
                        return Some(fresh);
                    }
                }
                // rubash#2276: a socket endpoint's spelling-open
                // fails ENXIO in GNU — decline the live serve (the
                // byte serve below declines too, and the caller
                // reports the alias layer's ENXIO).
                if file.is_socket || crate::fd::is_socket_handle(file.handle) {
                    return None;
                }
                Some(file)
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn dev_fd_operand_bytes(&mut self, fd: u32) -> Option<Vec<u8>> {
        // rubash#3964: fd 0's binding can be the FUNCTION_STDIN
        // channel (a function body's stdin, an in-process stage's
        // input) — the fd table then carries no fd-0 entry at all
        // and the serve below returned None, which callers report
        // as ENOENT (`cat /dev/stdin` inside a function on a pipe).
        // Presence of the channel is the binding (rubash#2111); it
        // is shadowed by a virtual fd-0 endpoint or a File endpoint
        // and never serves a closed fd 0 — the precedence
        // function_stdin_is_command_source judges for the text
        // consumers. The serve drains the channel: the offset
        // advances to the end, the accounting
        // stdin_string_for_command_mut applies to its own drain.
        if fd == 0
            && !self.fd_table.is_closed(0)
            && !matches!(
                self.fd_table.read_endpoint(0),
                Some(FdReadEndpoint::File(_))
            )
            && self.virtual_fd_stdin_remaining(0).is_none()
            && self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
        {
            let text = self.function_stdin_remaining().unwrap_or_default();
            let end = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN)
                .map(|input| input.len())
                .unwrap_or(0);
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), end.to_string());
            return Some(crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text));
        }
        let entry = self.fd_table.entries.get(&fd)?.clone();
        if entry.closed {
            return None;
        }
        // rubash#2276: a socket endpoint's spelling-open fails ENXIO
        // in GNU — never drain the stream for an operand. Callers
        // that report the failure consult fd_alias_spelling_open_error
        // for the reason.
        if self.fd_alias_spelling_open_error(fd).is_some() {
            return None;
        }
        if let Some(read) = &entry.read {
            // rubash#2256 (wave 2): fd 0 inherited from the process is
            // not exempt from the alias rule — when the process stdin
            // is a regular file, a child's open("/dev/fd/0") is fresh
            // (the kernel resolves the fd magic link to the file), so
            // the operand serves the whole file from offset 0 and the
            // process offset does not move. The resolver's fd-0 arm
            // names exactly that case (a regular-file endpoint is
            // covered by the File arm below as well); the drain of the
            // real fd 0 further down remains for pipes and terminals,
            // where GNU's open attaches to the same stream.
            if let Some(path) = self.fd_alias_reopen_path(fd) {
                if let Ok(bytes) = std::fs::read(path) {
                    return Some(bytes);
                }
            }
            // rubash#2256: a regular-file endpoint re-opens fresh for
            // an operand — the whole file from offset 0, and the
            // descriptor's own offset does not move (the stream serve
            // below would hand out only the remaining bytes and
            // consume them). A failed fresh read falls through to the
            // stream serve, as the alias open does.
            if let FdReadEndpoint::File(file) = read {
                if file.reopens_fresh() {
                    if let Ok(bytes) = std::fs::read(&file.path) {
                        return Some(bytes);
                    }
                }
            }
            if let Some(bytes) = self.fd_table.read_all_bytes(fd) {
                return Some(bytes);
            }
            // InheritedProcessStdin has no table-owned bytes: drain the
            // process's real fd 0 (GNU's dup shares it, so reading it here
            // advances the parent's offset the same way). Only stream
            // stdins reach this arm — a regular-file stdin was served
            // fresh by the resolver check above.
            return Some(match read {
                FdReadEndpoint::InheritedProcessStdin => {
                    let mut bytes = Vec::new();
                    let handle = crate::fd::process_std_handle(0);
                    loop {
                        match crate::fd::read_some(handle, 65536) {
                            Ok(chunk) if chunk.is_empty() => break,
                            Ok(chunk) => bytes.extend_from_slice(&chunk),
                            Err(_) => break,
                        }
                    }
                    bytes
                }
                _ => Vec::new(),
            });
        }
        match entry.write.as_ref()? {
            FdWriteEndpoint::File(file) => std::fs::read(&file.path).ok(),
            // GNU /dev/stdout is open("/proc/self/fd/1", O_RDONLY): a FRESH
            // open of the descriptor's target. When the inherited
            // stdout/stderr OS handle is a disk file, reopening reads its
            // bytes from offset 0. For pipes/consoles GNU's read blocks
            // (the reopened read end waits on the same pipe, or the tty
            // waits on the console) — empty keeps the operand
            // well-defined without hanging.
            FdWriteEndpoint::Stdout | FdWriteEndpoint::Stderr => {
                let os_fd = if matches!(entry.write, Some(FdWriteEndpoint::Stdout)) {
                    1
                } else {
                    2
                };
                match crate::fd::disk_file_path(crate::fd::process_std_handle(os_fd)) {
                    Some(path) => std::fs::read(path).ok(),
                    None => Some(Vec::new()),
                }
            }
            FdWriteEndpoint::CoprocStdin { .. }
            | FdWriteEndpoint::ProcessSubstitution { .. }
            // rubash#1898: a /dev/full write endpoint holds no
            // readable bytes.
            | FdWriteEndpoint::FullDevice
            // rubash#2042: neither does a 0644-class synthetic /proc
            // write binding (the entry's bytes ride the read side).
            | FdWriteEndpoint::ProcContentWrite
            // rubash#2385: neither does a complementary channel end
            // by itself — the queue's bytes ride the READ endpoint
            // the open paired it with (served by the read-side arms
            // above whenever the entry carries one).
            | FdWriteEndpoint::PipeChannel(_) => None,
        }
    }

    /// `&self` variant for command-substitution fast paths (the
    /// command_substitution chain is `&self` end to end): collects the
    /// `Capture` flush bytes for the caller to append to the child's
    /// captured stdout. fd-0 consumption is covered separately by the
    /// caller's FUNCTION_STDIN writeback, and temp/handle cleanup still
    /// runs through Drop.
    pub(in crate::executor) fn collect_dev_fd_capture(
        &self,
        m: &DevOperandMaterialization,
    ) -> Vec<u8> {
        let mut captured = Vec::new();
        for (temp, target) in &m.flushes {
            if !matches!(target, DevOperandFlush::Capture) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(temp) {
                captured.extend_from_slice(&bytes);
            }
        }
        captured
    }
}
