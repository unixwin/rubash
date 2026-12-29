use super::super::*;
use std::io::Write as _;

const ECHO_STACK_BUF_LEN: usize = 512;

#[inline]
fn is_echo_option(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    bytes.len() >= 2
        && bytes[0] == b'-'
        && bytes[1..].iter().all(|&b| matches!(b, b'n' | b'e' | b'E'))
}

#[inline]
fn arg_needs_echo_slow_path(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    // Raw-byte markers begin with U+E000 / U+E400 (UTF-8 lead byte 0xEE).
    // Leading `$` defers to `write_echo_decoded` for the `$'...'` ANSI-C
    // recovery path in `remove_residual_shell_quotes`.
    bytes.first() == Some(&b'$') || bytes.contains(&0xEE)
}

#[inline]
fn write_plain_echo_into(operands: &[String], display_newline: bool, out: &mut [u8]) {
    let mut pos = 0usize;
    for (idx, arg) in operands.iter().enumerate() {
        if idx > 0 {
            out[pos] = b' ';
            pos += 1;
        }
        let bytes = arg.as_bytes();
        out[pos..pos + bytes.len()].copy_from_slice(bytes);
        pos += bytes.len();
    }
    if display_newline {
        out[pos] = b'\n';
    }
}

impl Executor {
    pub(in crate::executor) fn execute_echo(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        self.exit_code = 0;
        let fast_path = self.classify_buffered_stdout_fast_path(cmd);
        if matches!(
            fast_path,
            Some(super::trap_stack_builtins::BufferedStdoutFastPath::DevNull)
        ) {
            // `echo` never writes to stderr or fails on its own; a single
            // literal `>/dev/null` redirect discards all output with no
            // side effects, skipping locale setup, arg cloning, formatting,
            // and the ordered redirect router.
            self.last_builtin_write_failed.set(false);
            return Ok(());
        }
        let echo_args = echo_args_without_background_marker(&cmd.words[1..]);

        let mut display_newline = true;
        let mut interpret_escapes = crate::builtins::shopt::xpg_echo_enabled();
        let mut opt_count = 0usize;
        while opt_count < echo_args.len() && is_echo_option(&echo_args[opt_count]) {
            for &option in &echo_args[opt_count].as_bytes()[1..] {
                match option {
                    b'n' => display_newline = false,
                    b'e' => interpret_escapes = true,
                    b'E' => interpret_escapes = false,
                    _ => unreachable!("validated by is_echo_option"),
                }
            }
            opt_count += 1;
        }
        let operands = &echo_args[opt_count..];

        // Plain fast path: no escape interpretation, not `echo alias ...`,
        // and no raw-byte / `$'-...` markers in operands.
        // Avoids both intermediate `Vec<u8>` allocations in `write_echo_decoded`,
        // the `\u`/`\U` locale scan, and the redundant `0xEE` re-scan on `DupFile`.
        let plain_fast = !interpret_escapes
            && operands.first().map(String::as_str) != Some("alias")
            && !operands.iter().any(|arg| arg_needs_echo_slow_path(arg));

        if plain_fast {
            let total_len = operands.iter().map(String::len).sum::<usize>()
                + operands.len().saturating_sub(1)
                + usize::from(display_newline);

            if total_len == 0 {
                return self.emit_echo_bytes(cmd, fast_path, &[], true);
            }
            if operands.len() == 1 && !display_newline {
                return self.emit_echo_bytes(cmd, fast_path, operands[0].as_bytes(), true);
            }
            if total_len <= ECHO_STACK_BUF_LEN {
                let mut stack_buf = [0u8; ECHO_STACK_BUF_LEN];
                write_plain_echo_into(operands, display_newline, &mut stack_buf[..total_len]);
                return self.emit_echo_bytes(cmd, fast_path, &stack_buf[..total_len], true);
            }
            let mut heap_buf = vec![0u8; total_len];
            write_plain_echo_into(operands, display_newline, &mut heap_buf);
            return self.emit_echo_bytes(cmd, fast_path, &heap_buf, true);
        }

        // rubash#1488: echo's \u/\U locale gate must observe this shell's
        // variable-table locale (a plain `LC_ALL=C` assignment counts, per
        // GNU's sv_lc* watchers), not just the process environment. Only
        // pay for the guard when escapes are interpreted and an operand
        // actually contains \u or \U.
        let _locale_guard = (interpret_escapes
            && operands.iter().any(|arg| {
                arg.as_bytes().contains(&b'\\') && (arg.contains("\\u") || arg.contains("\\U"))
            }))
        .then(|| crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars));
        let mut output = Vec::new();
        crate::builtins::echo::write_echo_decoded(
            echo_args.iter().map(String::as_str),
            &mut output,
        )?;
        self.emit_echo_bytes(cmd, fast_path, &output, false)
    }

    fn emit_echo_bytes(
        &mut self,
        cmd: &CommandNode,
        fast_path: Option<super::trap_stack_builtins::BufferedStdoutFastPath>,
        output: &[u8],
        known_marker_free: bool,
    ) -> Result<(), ExecuteError> {
        if let Some(super::trap_stack_builtins::BufferedStdoutFastPath::DupFile(file_fd)) =
            fast_path
        {
            let write_ok = if known_marker_free {
                output.is_empty() || crate::fd::write_all(file_fd.handle, output).is_ok()
            } else {
                let decoded = super::trap_stack_builtins::decode_raw_byte_marker_bytes(output);
                decoded.is_empty() || crate::fd::write_all(file_fd.handle, &decoded).is_ok()
            };
            if write_ok {
                self.last_builtin_write_failed.set(false);
                return Ok(());
            }
            // Write failed: fall through to slow path for exact sh_chkwrite diagnostic.
        }
        if self.route_builtin_buffered_output(cmd, output, &[])? {
            return Ok(());
        }

        if let Some(redirect) = &cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            if self.has_output_fd_target(&target) {
                self.write_output_fd_redirect(&target, output)?;
                return Ok(());
            }
            if target == "&2" {
                std::io::stderr().lock().write_all(output)?;
                return Ok(());
            }
            if is_closed_redirect_target(&target) || is_null_device(&target) {
                return Ok(());
            }
            let file =
                self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
            // rubash#1496: sh_chkwrite (builtins/common.c:320) — a failed
            // write is `echo: write error: <strerror>` from the builtin,
            // not a bare io error at the command boundary.
            if let Err(error) = (&file).write_all(output) {
                let message = format!(
                    "{}echo: write error: {}\n",
                    self.diagnostic_prefix(),
                    crate::posix_errors::message(&error)
                );
                self.write_default_stderr(message.as_bytes())?;
                self.exit_code = 1;
            }
            return Ok(());
        }

        if let Some(redirect) = &cmd.append {
            let target = self.expand_redirect_target(redirect);
            if self.has_output_fd_target(&target) {
                self.write_output_fd_redirect(&target, output)?;
                return Ok(());
            }
            if target == "&2" {
                std::io::stderr().lock().write_all(output)?;
                return Ok(());
            }
            if target == "&1" {
                std::io::stdout().lock().write_all(output)?;
                return Ok(());
            }
            if is_closed_redirect_target(&target) {
                return Ok(());
            }
            let file = open_redirect_append(
                &self.session_path(self.redirect_target_filesystem_path_for_write(&target)),
            )?;
            // rubash#1496: sh_chkwrite arm, as in the truncate path above.
            if let Err(error) = (&file).write_all(output) {
                let message = format!(
                    "{}echo: write error: {}\n",
                    self.diagnostic_prefix(),
                    crate::posix_errors::message(&error)
                );
                self.write_default_stderr(message.as_bytes())?;
                self.exit_code = 1;
            }
            return Ok(());
        }

        self.write_default_stdout(output)?;
        self.exit_code = 0;
        Ok(())
    }
}
