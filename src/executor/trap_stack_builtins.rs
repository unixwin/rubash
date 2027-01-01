use super::*;

mod buffered_output;

pub(in crate::executor) use buffered_output::{
    decode_raw_byte_marker_bytes, BufferedStdoutFastPath, OrderedOutputLog,
};

impl Executor {
    pub(in crate::executor) fn execute_trap(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // rubash#2638: GNU display_traps (builtins/trap.def:333) emits
        // each operand's listing or invalid-spec diagnostic in operand
        // order through the command's descriptors; the separate-Vec
        // flush emitted every listing before any diagnostic, so a
        // merged stream (2>&1) reordered them. The OrderedOutputLog
        // (rubash#2699) preserves the production order across both fds.
        let log = OrderedOutputLog::new();
        let status = crate::builtins::trap::execute_with_io_for_platform(
            &cmd.words[1..],
            &mut self.shell_state.env_vars,
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
            self.shell_state.platform,
        )?;
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        // GNU execute_cmd.c:4886-4888: a special builtin whose status
        // exceeds EX_SHERRBASE has it converted (EX_USAGE 258 ->
        // EX_BADUSAGE 2, EX_UTILERROR 263 -> EXECUTION_FAILURE 1) and
        // marks special_builtin_failed; the :1004-1017 check then exits
        // a non-interactive POSIX shell in an untested context. trap's
        // layer returns the RAW code only from the POSIX reset-by-name
        // face (builtins/trap.rs EX_USAGE_INTERNAL, `trap USR1`); its
        // other usage faces (invalid option, -p with -P, -P without a
        // signal, a single non-signal argument) return the converted
        // EX_USAGE (2) — and within trap's status vocabulary 2 is only
        // ever a usage face (bad signal specs are EXECUTION_FAILURE),
        // so both conventions mark the failure here.
        //
        // rubash#2117: the exit itself is adjudicated by the ONE gate
        // in execute_materialized_command. This wrapper previously
        // converted inline (an immediate ExitCode when posix +
        // non-interactive), which pre-empted the gate's tested-context
        // (execute_cmd.c:1004's ignore_return/invert), `command'-builtin
        // suppression (execute_cmd.c:4657-4666) and ERR-trap
        // adjudication: `trap USR1 || x`, `command trap USR1` and a
        // benign ERR trap all exited where GNU continues. Every
        // dispatch arm for `trap` (late slot, direct `builtin' route,
        // `command' re-dispatch) completes inside an enclosing simple
        // command whose gate — or, for `command', the re-dispatch's
        // flag clear — owns the verdict, so marking is sufficient.
        if status > 256 {
            self.special_builtin_failed.set(true);
            let converted = match status {
                258..=259 => 2, // EX_USAGE, EX_BADSYNTAX -> EX_BADUSAGE
                _ => 1,         // EX_UTILERROR etc. -> EXECUTION_FAILURE
            };
            return Ok(converted);
        }
        if status == crate::builtins::trap::EX_USAGE {
            self.special_builtin_failed.set(true);
        }
        Ok(status)
    }

    pub(in crate::executor) fn execute_help(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // help.def's listing reads COLUMNS through get_string_value
        // (general.c default_columns) and picks its column renderer by
        // the active locale's MB_CUR_MAX — both are session state, so
        // they travel from this variable table, not the process env.
        // Only the bare listing reads them, and it needs every argument
        // to be an option word; a topic operand never does.
        let listing_possible = cmd.words[1..]
            .iter()
            .all(|word| word.starts_with('-') && word != "-");
        let layout = if listing_possible {
            crate::builtins::help::HelpListingLayout {
                columns_var: self.shell_state.env_vars.get("COLUMNS").cloned(),
                multibyte: crate::locale::locale_name_selects_utf8(
                    &crate::locale::locale_name_from_vars(&self.shell_state.env_vars),
                ),
            }
        } else {
            crate::builtins::help::HelpListingLayout {
                columns_var: None,
                multibyte: false,
            }
        };
        let status = crate::builtins::help::execute_with_io_and_layout(
            &cmd.words[1..],
            &mut stdout,
            &mut stderr,
            &layout,
        )?;
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_stack_builtin(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::pushd::StackBuiltin,
    ) -> Result<i32, ExecuteError> {
        let name = match builtin {
            crate::builtins::pushd::StackBuiltin::Pushd => "pushd",
            crate::builtins::pushd::StackBuiltin::Popd => "popd",
            crate::builtins::pushd::StackBuiltin::Dirs => "dirs",
        };
        let row = super::builtin_table::builtin_table_row(name)
            .unwrap_or_else(|| panic!("{name} row in BUILTIN_TABLE"));
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // rubash#3336: pushd/popd move the session cwd exactly the way
        // cd does — every GNU route goes through cd_builtin
        // (builtins/pushd.def:298 the Dir operand, :265/:284 the
        // rotations via change_to_temp -> cd_to_string, :400 popd's
        // top via cd_to_string), and cd_builtin moves the PROCESS cwd
        // with chdir (builtins/cd.def:600 change_to_directory), so a
        // GNU child simply inherits it (execute_cmd.c:5771
        // execute_disk_command forks via make_child, no chdir). Under
        // G-02 the process never chdirs, so the spawn stamp can only
        // place a child in a deleted directory through the cwd-anchor
        // fd — and the anchor is warmed by the cd funnels only. A
        // pushd-entered directory therefore left the anchor naming the
        // pre-pushd directory; once the entered directory was deleted,
        // the stamp found no anchor for the session cwd and fell
        // through unstamped, running children in the process (startup)
        // cwd. Warm the anchor whenever the builtin moved the session
        // cwd, mirroring execute_cd — gated on the move, not the
        // status, because a readonly-bind failure still leaves the
        // chdir standing (pushd.rs G-02), and a no-move success
        // (pushd -n, dirs) needs no refresh.
        let cwd_before = self.shell_state.cwd.clone();
        let stack_top_before =
            crate::builtins::pushd::load_stack_carrier(&self.shell_state.env_vars)
                .into_iter()
                .next();
        let status = {
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::pushd::execute_with_io(
                row,
                builtin,
                cmd.words[1..].iter().map(String::as_str),
                &mut self.shell_state.env_vars,
                &mut self.shell_state.cwd,
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        };
        // GNU pushd.def:296-302 delegates the Dir operand to
        // cd_builtin, so pushd/popd are cd-family movers: a move must
        // maintain the same session cwd state cd maintains
        // (rubash#3335) — the stored logical cwd
        // (the_current_working_directory, builtins/common.c:589) and
        // the cwd inode anchor (rubash#3198). Without the anchor, a
        // later cd from a deleted cwd strands on the dead spelling
        // (`cd ..` rc 1 after a pushd entry); without the logical
        // value, the make_absolute base falls back to the physical
        // spelling (a symlinked pushd entry binds "$R/a/real/."
        // instead of "$R/link/."). -n moves nothing and dirs never
        // moves, so the update is gated on an actual move.
        //
        // rubash#3421: the gate is the MOVE, not the status, and the
        // value is the move's logical spelling, not the env PWD.
        // GNU updates tcwd in change_to_directory (builtins/cd.def
        // :600-619) before bindpwd runs, so a readonly-bind failure
        // (status 1, chdir standing) still leaves tcwd at the new
        // directory — and bindpwd reads that value, it does not
        // rewrite it. The env PWD is stale exactly then (the bind
        // never landed), so reading it would keep the stale value;
        // the stack carrier's element 0 is the move's logical
        // spelling on every move path (Dir/rotation/swap/popd-top:
        // pushd.rs saves it even on its bind-failure early
        // returns), so it is the value tcwd must follow. With the
        // stale value, a later `cd .` probed "$D/." (which
        // canonicalizes) instead of "$D/a/." (which does not), so the
        // deleted-dot arm never fired and the getcwd diagnostic was
        // lost; `pwd -L` likewise read the stale spelling.
        let moved = self.shell_state.cwd != cwd_before;
        let stack_top_after =
            crate::builtins::pushd::load_stack_carrier(&self.shell_state.env_vars)
                .into_iter()
                .next();
        let logical_moved = stack_top_after
            .as_ref()
            .is_some_and(|top| Some(top) != stack_top_before.as_ref());
        if moved || logical_moved {
            let logical = stack_top_after.or_else(|| self.shell_state.env_vars.get("PWD").cloned());
            if let Some(logical) = logical {
                self.shell_state.logical_cwd = Some(logical);
            }
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.sync_cd_variables();
        // rubash#3198: warm the cwd inode anchor at the moment the
        // directory is entered, as execute_cd does, so a later unlink
        // of the directory cannot strand the verbatim fallback. The
        // gate is the move itself (rubash#3336), which subsumes the
        // status-0 case: a readonly-bind failure still leaves the
        // chdir standing.
        if self.shell_state.cwd != cwd_before {
            self.refresh_cwd_anchor();
        }
        Ok(status)
    }
}

#[cfg(test)]
mod redir_fastpath_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::{parse, CommandNode};

    /// Legacy pre-fastpath implementation retained for differential testing.
    fn write_buffered_builtin_output_legacy(
        executor: &mut Executor,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<(), ExecuteError> {
        if stdout.is_empty()
            && stderr.is_empty()
            && cmd.redirects.is_empty()
            && cmd.redirect_in.is_none()
            && cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none()
            && cmd.heredoc.is_none()
            && cmd.heredoc_body.is_none()
            && cmd.here_string.is_none()
            && cmd.here_string_carrier.is_none()
            && cmd.heredoc_redirects.is_empty()
        {
            executor.last_builtin_write_failed.set(false);
            return Ok(());
        }
        if let Some(error) = executor.buffered_builtin_input_redirect_error(cmd) {
            let mut line = Vec::new();
            let _ = writeln!(
                &mut line,
                "{}{}",
                executor.error_prefix(),
                crate::posix_errors::message(&error)
            );
            let _ = executor.write_redirect_diagnostic_routed(cmd, &line);
            executor.exit_code = 1;
            executor.last_builtin_write_failed.set(true);
            return Ok(());
        }
        let stdout = decode_raw_byte_marker_bytes(stdout);
        let stderr = decode_raw_byte_marker_bytes(stderr);
        if executor.route_builtin_buffered_output_ordered(cmd, &stdout, &stderr, false)? {
            return Ok(());
        }
        executor.write_buffered_stdout_block(cmd, &stdout)?;
        executor.write_buffered_stderr_block(cmd, &stderr)
    }

    fn parse_single_cmd(script: &str) -> CommandNode {
        let tokens = tokenize(script);
        let ast = parse(&tokens);
        ast.commands
            .into_iter()
            .next()
            .expect("expected CommandNode")
    }

    #[test]
    fn fastpath_devnull_matches_legacy() {
        for script in [
            "echo hi >/dev/null",
            "echo hi >>/dev/null",
            "echo hi >|/dev/null",
            "echo hi 1>/dev/null",
            "echo hi &>/dev/null",
            "echo hi &>>/dev/null",
        ] {
            let cmd = parse_single_cmd(script);
            let mut fast = Executor::new();
            let mut legacy = Executor::new();
            assert!(
                matches!(
                    fast.classify_buffered_stdout_fast_path(&cmd),
                    Some(BufferedStdoutFastPath::DevNull)
                ),
                "expected DevNull fast path for `{script}`"
            );
            fast.write_buffered_builtin_output(&cmd, b"hello\n", b"")
                .unwrap();
            write_buffered_builtin_output_legacy(&mut legacy, &cmd, b"hello\n", b"").unwrap();
            assert_eq!(
                fast.last_builtin_write_failed.get(),
                legacy.last_builtin_write_failed.get()
            );
            assert_eq!(fast.exit_code, legacy.exit_code);
        }
    }

    #[test]
    fn fastpath_dup_fd_file_matches_legacy() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let p_fast = dir.join(format!("rubash_fastpath_dup_fast_{pid}.txt"));
        let p_legacy = dir.join(format!("rubash_fastpath_dup_legacy_{pid}.txt"));
        let _ = std::fs::remove_file(&p_fast);
        let _ = std::fs::remove_file(&p_legacy);

        let mut fast = Executor::new();
        let mut legacy = Executor::new();
        let f_fast =
            crate::executor::fd_table::FileFd::open_write(p_fast.clone(), false, false).unwrap();
        let f_legacy =
            crate::executor::fd_table::FileFd::open_write(p_legacy.clone(), false, false).unwrap();
        fast.fd_table.entries.insert(
            3,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(crate::executor::fd_table::FdWriteEndpoint::File(f_fast)),
                closed: false,
                dynamic: false,
            },
        );
        legacy.fd_table.entries.insert(
            3,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(crate::executor::fd_table::FdWriteEndpoint::File(f_legacy)),
                closed: false,
                dynamic: false,
            },
        );

        let cmd = parse_single_cmd("echo hi >&3");
        assert!(matches!(
            fast.classify_buffered_stdout_fast_path(&cmd),
            Some(BufferedStdoutFastPath::DupFile(_))
        ));

        for payload in [&b"alpha\n"[..], &b"beta\n"[..], &b""[..]] {
            fast.write_buffered_builtin_output(&cmd, payload, b"")
                .unwrap();
            write_buffered_builtin_output_legacy(&mut legacy, &cmd, payload, b"").unwrap();
            assert_eq!(
                fast.last_builtin_write_failed.get(),
                legacy.last_builtin_write_failed.get()
            );
        }

        // Also test chunks path (`printf` style).
        let mut log_fast = OrderedOutputLog::new();
        log_fast.mark_stdout_final_bytes();
        std::io::Write::write_all(&mut log_fast.stdout_writer(), b"gamma\n").unwrap();
        fast.write_buffered_builtin_output_chunks(&cmd, &log_fast)
            .unwrap();
        write_buffered_builtin_output_legacy(&mut legacy, &cmd, b"gamma\n", b"").unwrap();

        let fast_bytes = std::fs::read(&p_fast).unwrap();
        let legacy_bytes = std::fs::read(&p_legacy).unwrap();
        assert_eq!(fast_bytes, b"alpha\nbeta\ngamma\n");
        assert_eq!(fast_bytes, legacy_bytes);

        let _ = std::fs::remove_file(&p_fast);
        let _ = std::fs::remove_file(&p_legacy);
    }

    #[test]
    fn fastpath_declines_restricted_closed_and_move_close() {
        let mut restricted = Executor::new();
        restricted
            .shell_state
            .env_vars
            .insert("__RUBASH_SETOPT_restricted".to_string(), "1".to_string());
        let devnull_cmd = parse_single_cmd("echo hi >/dev/null");
        assert!(restricted
            .classify_buffered_stdout_fast_path(&devnull_cmd)
            .is_none());

        let normal = Executor::new();
        for script in [
            "echo hi >&9",
            "echo hi >&3-",
            "echo hi >/dev/null 2>&1",
            "echo hi >/dev/null </dev/null",
        ] {
            let cmd = parse_single_cmd(script);
            assert!(
                normal.classify_buffered_stdout_fast_path(&cmd).is_none(),
                "expected slow path for `{script}`"
            );
        }
    }
}
