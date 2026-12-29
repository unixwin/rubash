#[path = "read_ops_table.rs"]
mod table;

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
}
