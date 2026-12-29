use super::*;

impl Executor {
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
