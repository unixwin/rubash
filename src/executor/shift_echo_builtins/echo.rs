use super::super::*;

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
        // rubash#1488: echo's \u/\U locale gate must observe this shell's
        // variable-table locale (a plain `LC_ALL=C` assignment counts, per
        // GNU's sv_lc* watchers), not just the process environment. Only
        // pay for the guard when an argument actually contains \u or \U.
        let _locale_guard = echo_args
            .iter()
            .any(|arg| arg.contains("\\u") || arg.contains("\\U"))
            .then(|| crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars));
        let mut output = Vec::new();
        crate::builtins::echo::write_echo_decoded(
            echo_args.iter().map(String::as_str),
            &mut output,
        )?;
        if let Some(super::trap_stack_builtins::BufferedStdoutFastPath::DupFile(file_fd)) =
            fast_path
        {
            let decoded = super::trap_stack_builtins::decode_raw_byte_marker_bytes(&output);
            if decoded.is_empty() || crate::fd::write_all(file_fd.handle, &decoded).is_ok() {
                self.last_builtin_write_failed.set(false);
                return Ok(());
            }
            // Write failed: fall through to slow path for exact sh_chkwrite diagnostic.
        }
        if self.route_builtin_buffered_output(cmd, &output, &[])? {
            return Ok(());
        }

        if let Some(redirect) = &cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            if self.has_output_fd_target(&target) {
                self.write_output_fd_redirect(&target, &output)?;
                return Ok(());
            }
            if target == "&2" {
                crate::builtins::echo::write_echo_decoded(
                    echo_args.iter().map(String::as_str),
                    &mut std::io::stderr().lock(),
                )?;
                return Ok(());
            }
            if is_closed_redirect_target(&target) || is_null_device(&target) {
                crate::builtins::echo::write_echo_decoded(
                    echo_args.iter().map(String::as_str),
                    &mut std::io::sink(),
                )?;
                return Ok(());
            }
            let mut file =
                self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
            // rubash#1496: sh_chkwrite (builtins/common.c:320) — a failed
            // write is `echo: write error: <strerror>` from the builtin,
            // not a bare io error at the command boundary.
            if let Err(error) = crate::builtins::echo::write_echo_decoded(
                echo_args.iter().map(String::as_str),
                &mut file,
            ) {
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
                let mut output = Vec::new();
                crate::builtins::echo::write_echo_decoded(
                    echo_args.iter().map(String::as_str),
                    &mut output,
                )?;
                self.write_output_fd_redirect(&target, &output)?;
                return Ok(());
            }
            if target == "&2" {
                crate::builtins::echo::write_echo_decoded(
                    echo_args.iter().map(String::as_str),
                    &mut std::io::stderr().lock(),
                )?;
                return Ok(());
            }
            if target == "&1" {
                crate::builtins::echo::write_echo_decoded(
                    echo_args.iter().map(String::as_str),
                    &mut std::io::stdout().lock(),
                )?;
                return Ok(());
            }
            if is_closed_redirect_target(&target) {
                crate::builtins::echo::write_echo_decoded(
                    echo_args.iter().map(String::as_str),
                    &mut std::io::sink(),
                )?;
                return Ok(());
            }
            let mut file = open_redirect_append(
                &self.session_path(self.redirect_target_filesystem_path_for_write(&target)),
            )?;
            // rubash#1496: sh_chkwrite arm, as in the truncate path above.
            if let Err(error) = crate::builtins::echo::write_echo_decoded(
                echo_args.iter().map(String::as_str),
                &mut file,
            ) {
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

        self.write_default_stdout(&output)?;
        self.exit_code = 0;
        Ok(())
    }
}
