//! Option parsing, target path resolution, external process spawning, and environment helpers for `exec`.

use super::*;

pub(super) fn parse_options<W>(
    args: &[String],
    stderr: &mut W,
    prefix: &str,
    clean_env: &mut bool,
    login: &mut bool,
    argv0: &mut Option<String>,
    help: &mut bool,
) -> io::Result<Option<usize>>
where
    W: Write,
{
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        if arg == "--" {
            return Ok(Some(index + 1));
        }
        // GNU exec.def's getopt table maps --help to CASE_HELPOPT: print
        // the long help to stdout and fail with EX_USAGE (rubash#1229).
        // Checked only in option position: after `--`, or consumed as
        // -a's argument, "--help" is data, exactly as under getopt.
        if arg == "--help" {
            *help = true;
            return Ok(None);
        }
        let Some(options) = arg.strip_prefix('-') else {
            break;
        };
        if options.is_empty() {
            break;
        }

        for (offset, option) in options.char_indices() {
            match option {
                'c' => *clean_env = true,
                'l' => *login = true,
                'a' => {
                    let rest = &options[offset + option.len_utf8()..];
                    if !rest.is_empty() {
                        *argv0 = Some(rest.to_string());
                        break;
                    }
                    index += 1;
                    let Some(name) = args.get(index) else {
                        writeln!(stderr, "{prefix}exec: -a: option requires an argument")?;
                        write_usage(stderr)?;
                        return Ok(None);
                    };
                    *argv0 = Some(name.clone());
                    break;
                }
                _ => {
                    writeln!(stderr, "{prefix}exec: -{option}: invalid option")?;
                    write_usage(stderr)?;
                    return Ok(None);
                }
            }
        }
        index += 1;
    }

    Ok(Some(index))
}

/// The exec target word before absolutization: exec.def:151 hands
/// full_pathname `command`, which is the typed word itself for a
/// slash-bearing name (absolute_program; findcmd.c:385-387 never
/// searches it) and the search's as-written `<elem>/<name>` join
/// otherwise (findcmd.c find_in_path_element's sh_makepath) — the
/// shared spawn funnel's name (`path::spawn_exec_name`). A resolution
/// the walk did not itself produce (a hash-table hit, or any non-unix
/// lookup, whose recorded form is the resolved path) keeps the
/// resolved program's rendering. Folded like every other probe and
/// diagnostic in this file (rubash#3076): the word names the raw file.
fn exec_target_word(
    command_name: &str,
    program: &std::path::Path,
    env_vars: &crate::shell::var_table::VarTable,
) -> String {
    let folded = crate::executor::substitution_metadata::fold_literal_char_escapes(command_name);
    crate::executor::path::spawn_exec_name(&folded, program, env_vars)
        .or_else(|| crate::executor::path::has_path_separator(&folded).then(|| folded.clone()))
        .unwrap_or_else(|| program.to_string_lossy().into_owned())
}

/// GNU general.c:931-943 full_pathname, the exec builtin's rebinding
/// of its target (exec.def:172 `com2 = full_pathname (command)`): an
/// absolute word is returned verbatim (general.c:937-938); anything
/// else is `sh_makepath (NULL, file, MP_DOCWD|MP_RMDOT)`
/// (lib/sh/makepath.c) — the current working directory, one `/`
/// unless the directory already ends in one, then the word with ONE
/// leading `./` removed (MP_RMDOT strips exactly `dir[0] == '.' &&
/// dir[1] == '/'`). Nothing else is canonicalized: `././s`, `a/./s`,
/// `a/../s` and `.//s` keep their remaining components (rubash#3316;
/// GNU 5.3.20 probe: `exec ././s.sh` -> $0 `$PWD/./s.sh`,
/// `exec sub/../s.sh` -> `$PWD/sub/../s.sh`). The result is both the
/// execve filename — so the kernel hands it to a `#!` interpreter as
/// the script name — and the name shell_execve's failure reports
/// carry (file_error / sys_error on `command`).
pub(super) fn full_pathname(word: &str, cwd: &std::path::Path) -> String {
    // The `\` fold and the `X:/` drive test are Win32-host path syntax,
    // not GNU semantics: general.h's ABSPATH arm is `x[0]=='/'` only
    // (the `!defined(__CYGWIN__)` side carries no drive notion either),
    // and on Unix `\` is an ordinary filename byte while `D:/x` is a
    // relative path. Gate both to Windows so a Unix execve sees the
    // word's original bytes.
    let word = if cfg!(windows) {
        word.replace('\\', "/")
    } else {
        word.to_owned()
    };
    let bytes = word.as_bytes();
    let absolute = word.starts_with('/')
        || (cfg!(windows) && bytes.len() >= 3 && bytes[1] == b':' && bytes[2] == b'/');
    if absolute {
        return word;
    }
    // G-02: general.c's "current working directory" is the session cwd.
    let cwd = if cfg!(windows) {
        cwd.to_string_lossy().replace('\\', "/")
    } else {
        cwd.to_string_lossy().into_owned()
    };
    let rest = word.strip_prefix("./").unwrap_or(&word);
    if cwd.ends_with('/') {
        format!("{cwd}{rest}")
    } else {
        format!("{cwd}/{rest}")
    }
}

/// The reported name for a failed spawn on the exec face: GNU
/// builtins/exec.def:172 hands shell_execve `full_pathname (command)`,
/// and shell_execve reports every refusal against that string
/// (rubash#3148, rubash#3316).
fn exec_report_name(
    command_name: &str,
    program: &std::path::Path,
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
) -> String {
    full_pathname(&exec_target_word(command_name, program, env_vars), cwd)
}

/// GNU shell_execve (execute_cmd.c:6126-6198) reporting for a failed
/// spawn on the exec builtin face, shared by every spawn site in this
/// file (the process-replacement attempt and both simulation arms):
/// the classification is the executor's `spawn_error_diagnostic`
/// (rubash#2755) — the bad-interpreter refusal takes the sys_error
/// prolog (error.c:275: no line segment, and no `exec:` infix; this
/// is not a builtin_error report), the sibling classifications keep
/// the line segment, and the reported name is the exec.def:172
/// full_pathname form. Returns the exit status.
pub(super) fn report_exec_spawn_failure<E: Write>(
    program: &std::path::Path,
    command_name: &str,
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    error: &io::Error,
    stderr: &mut E,
) -> io::Result<i32> {
    let (message, status, sys_error) = crate::executor::spawn_error_diagnostic(program, cwd, error);
    let prefix = if sys_error {
        sys_error_prefix(env_vars)
    } else {
        diagnostic_prefix(env_vars)
    };
    let name = exec_report_name(command_name, program, env_vars, cwd);
    writeln!(stderr, "{prefix}{name}: {message}")?;
    Ok(status)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_external_exec<W, E>(
    executor: Option<&mut Executor>,
    program: &std::path::Path,
    command_name: &str,
    operands: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    clean_env: bool,
    argv0: Option<&str>,
    cwd: &std::path::Path,
    child_stdin: Stdio,
    stdout: &mut W,
    stderr: &mut E,
    setup: &crate::executor::ChildFdSetup,
) -> Result<i32, ExecuteError>
where
    W: Write,
    E: Write,
{
    // rubash#3310: the SUBSHELL_PAREN latch (see in_subshell_paren).
    let in_subshell_paren = in_subshell_paren(executor.as_deref());
    let mut process = external_exec_process(
        program,
        command_name,
        operands,
        env_vars,
        clean_env,
        argv0,
        cwd,
        setup.cwd_stamp(),
        in_subshell_paren,
    );
    setup.apply(&mut process);
    process.stdout(Stdio::piped()).stderr(Stdio::piped());
    // std's Command::output() defaults stdin to Stdio::null() when .stdin()
    // is never called — a capture-path `$(exec cat)` then reads EOF on a
    // descriptor GNU keeps open (subst.c command_substitute only dup2's fd
    // 1 for the capture pipe), which is exactly rubash#575. The channel is
    // therefore explicit here, resolved by the caller from fd-table
    // endpoint 0.
    process.stdin(child_stdin);

    let mut child = match process
        .spawn()
        .inspect(|child| crate::executor::path::adopt_orphan_console(child.id()))
    {
        Ok(child) => child,
        Err(error) => {
            return report_exec_spawn_failure(program, command_name, env_vars, cwd, &error, stderr)
                .map_err(ExecuteError::from);
        }
    };
    let spawned_pid = child.id();
    // rubash#3401 (face 3): `wait_with_output()` blocks in the OS wait
    // with no observe point, and a piped child that fills its capture
    // buffers blocks forever unless the pipes are drained — so drain
    // both pipes on reader threads (std's `wait_with_output` shape) and
    // wait through the draining wait. On a termsig the drain kills and
    // reaps the child first and the unwind propagates with the output
    // discarded (the shell is dying); the reader handles are dropped
    // rather than joined there, so a grandchild holding a pipe open
    // cannot stall the death — the threads finish on EOF in the
    // background of the exiting process.
    let stdout_reader = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    // With a session executor, wait through the draining wait; without
    // one (the standalone entry) the bare wait is correct — no mailbox
    // defers the signal and the disposition is SIG_DFL, so the process
    // dies at delivery exactly as GNU does for an untrapped termsig.
    let status = match executor {
        Some(executor) => crate::executor::wait_fg_child_draining(executor, &mut child)?,
        None => child.wait().map_err(ExecuteError::from)?,
    };
    let stdout_bytes = stdout_reader
        .map(|handle| handle.join().unwrap_or_default())
        .unwrap_or_default();
    let stderr_bytes = stderr_reader
        .map(|handle| handle.join().unwrap_or_default())
        .unwrap_or_default();
    record_exec_signal_death(spawned_pid, &status);
    stdout.write_all(&stdout_bytes)?;
    stderr.write_all(&stderr_bytes)?;
    Ok(crate::executor::wait_status::process_exit_status(&status))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_external_exec_with_stdio<E>(
    executor: Option<&mut Executor>,
    program: &std::path::Path,
    command_name: &str,
    operands: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    clean_env: bool,
    argv0: Option<&str>,
    cwd: &std::path::Path,
    child_stdout: Stdio,
    child_stderr: Stdio,
    child_stdin: Stdio,
    stderr: &mut E,
    close_fds: &[u32],
    setup: &crate::executor::ChildFdSetup,
) -> Result<i32, ExecuteError>
where
    E: Write,
{
    // rubash#3310: same SUBSHELL_PAREN latch as run_external_exec
    // above (see in_subshell_paren for the mapping and the
    // pipeline-element gap).
    let in_subshell_paren = in_subshell_paren(executor.as_deref());
    let mut process = external_exec_process(
        program,
        command_name,
        operands,
        env_vars,
        clean_env,
        argv0,
        cwd,
        setup.cwd_stamp(),
        in_subshell_paren,
    );
    setup.apply(&mut process);
    process.stdout(child_stdout).stderr(child_stderr);
    // rubash#2803: genuinely closed std fds (see
    // execute_with_child_stdio_closing): std arranges the inherited
    // descriptors first, then the pre_exec closures run, so the
    // close lands on the arranged slot before execve.
    #[cfg(unix)]
    if !close_fds.is_empty() {
        let close_fds = close_fds.to_vec();
        unsafe {
            use std::os::unix::process::CommandExt;
            process.pre_exec(move || {
                for fd in &close_fds {
                    libc::close(*fd as std::os::unix::io::RawFd);
                }
                Ok(())
            });
        }
    }
    let _ = close_fds;
    // Explicit for symmetry with run_external_exec: `.status()` would
    // inherit by default, but every spawn site of the exec builtin must
    // state its child-stdin source (fd-table endpoint 0 resolution),
    // never the std default (rubash#575).
    process.stdin(child_stdin);

    let mut child = match process
        .spawn()
        .inspect(|child| crate::executor::path::adopt_orphan_console(child.id()))
    {
        Ok(child) => child,
        Err(error) => {
            return report_exec_spawn_failure(program, command_name, env_vars, cwd, &error, stderr)
                .map_err(ExecuteError::from);
        }
    };
    let spawned_pid = child.id();
    // rubash#3401 (face 3): the bare `child.wait()` here had no observe
    // point — a termsig rode out the whole child. Route the wait through
    // the draining wait (10ms try_wait slices + the mailbox drain); on a
    // termsig it kills and reaps the child first, then unwinds.
    // With a session executor, wait through the draining wait; without
    // one (the standalone entry) the bare wait is correct — no mailbox
    // defers the signal and the disposition is SIG_DFL, so the process
    // dies at delivery exactly as GNU does for an untrapped termsig.
    let status = match executor {
        Some(executor) => crate::executor::wait_fg_child_draining(executor, &mut child)?,
        None => child.wait().map_err(ExecuteError::from)?,
    };
    record_exec_signal_death(spawned_pid, &status);
    Ok(crate::executor::wait_status::process_exit_status(&status))
}

/// rubash#3310: whether the exec builtin runs inside a `( )`
/// subshell — GNU builtins/exec.def:200 skips the SHLVL decrement
/// there (SUBSHELL_PAREN). Rubash carries no SUBSHELL_PAREN bit;
/// the latch set at every `( )` region entry (ast_exec flat region,
/// compound_exec scoped subshell, the comsub body's stripped `( )`
/// group) is subshell_login_cleared — a plain `$( )` body leaves it
/// clear, and a respawned child (background `&`, procsub) starts
/// from a fresh executor with it clear, so the latch tracks the
/// paren boundary for the shapes the builtin can observe. Known gap:
/// a pipeline element also sets the latch (pipeline_exec.rs), while
/// GNU decrements there (SUBSHELL_FORK/SUBSHELL_PIPE, no PAREN) —
/// that face is left for a follow-up with a real stage marker, not
/// an fd-shape heuristic.
pub(super) fn in_subshell_paren(executor: Option<&crate::executor::Executor>) -> bool {
    executor
        .map(|exec| exec.shell_state.subshell_login_cleared.get())
        .unwrap_or(false)
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn external_exec_process(
    program: &std::path::Path,
    command_name: &str,
    operands: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    clean_env: bool,
    argv0: Option<&str>,
    cwd: &std::path::Path,
    cwd_stamp: crate::executor::ChildCwdStamp,
    in_subshell_paren: bool,
) -> Command {
    // GNU builtins/exec.def (exec_builtin): `com2 = full_pathname (command)`
    // rebinds the exec target to its absolute path before shell_execve, so
    // a script run through `exec` reports the absolute path as its $0 (the
    // ENOEXEC re-entry at execute_cmd.c:6252 passes `command` as the new
    // script name). Non-script targets keep the dispatcher word form.
    // rubash#3415: a resolvable non-shell `#!` interpreter is spawned
    // directly (GNU execute_shell_script, execute_cmd.c:6001-6043) before
    // the shell wrap below can run the script as bash. Both wraps — and
    // the execve filename below — take the same com2 string: the target
    // word rebound by full_pathname (exec.def:172).
    let exec_filename = full_pathname(&exec_target_word(command_name, program, env_vars), cwd);
    let mut process = if let Some((command, _)) = crate::executor::path::shebang_interpreter_command(
        program,
        &exec_filename,
        operands,
        env_vars,
    ) {
        command
    } else if let Some((command, _)) =
        crate::executor::path::shell_wrapped_command(program, &exec_filename, operands, env_vars)
    {
        command
    } else {
        // Non-script targets get the command word as typed for argv[0]
        // (shell_execve via external_command_for_named_program), NOT the
        // resolved program's file stem: `exec /usr/bin/bash -c 'echo $0'`
        // reports /usr/bin/bash in GNU (rubash#1227).
        // rubash#2442/#3316: the execve filename is the funnel's
        // word (exec_target_word) rebound by full_pathname
        // (exec.def:172, handed to shell_execve at exec.def:231) — not
        // the session-anchored program, whose cwd join keeps a `./`
        // the GNU rebinding strips — so a `#!` script run through
        // `exec` sees the full_pathname string as its $0.
        let (command, _) = crate::executor::path::external_command_for_named_program_with_exec_name(
            program,
            Some(command_name),
            operands,
            env_vars,
            env_vars
                .get("BASH_ARGV0")
                .is_some_and(|value| !value.is_empty()),
            Some(&exec_filename),
        );
        command
    };

    // GNU shell_execve hands argv0 to execve verbatim (rubash#1132).
    #[cfg(unix)]
    if let Some(argv0) = argv0 {
        use std::os::unix::process::CommandExt;
        process.arg0(argv0);
    }
    let _ = argv0;
    // G-02: the exec'd image starts in the session cwd (for the true
    // replacement path, std's exec applies the chdir before execve).
    // rubash#3286: the stamp is the Executor's stamp_spawn_cwd
    // decision carried on ChildFdSetup — a resolving cwd keeps
    // current_dir; a dead cwd the anchor names becomes the same
    // pre_exec fchdir the Command faces register (the child is born
    // in the session's dead inode, as GNU's inherited cwd is); a
    // dead cwd no anchor names stays unstamped rather than failing
    // the spawn on the dead spelling.
    match cwd_stamp {
        crate::executor::ChildCwdStamp::Path => {
            // rubash#4471: the exec stamp crosses the same
            // CreateProcessW lpCurrentDirectory boundary as the
            // Command faces — a deep session cwd takes the shallow
            // junction alias (a shallow cwd passes through unchanged).
            process.current_dir(crate::executor::spawn_cwd_for_command(cwd));
        }
        crate::executor::ChildCwdStamp::AnchorFd(fd) => {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                // SAFETY: the closure runs in the forked child (or in
                // process for Command::exec) before execve and only
                // fchdir's onto the anchor handle the session state
                // keeps open — the same contract stamp_spawn_cwd's
                // closure documents; fchdir is async-signal-safe.
                unsafe {
                    process.pre_exec(move || {
                        if libc::fchdir(fd) == 0 {
                            Ok(())
                        } else {
                            Err(std::io::Error::last_os_error())
                        }
                    });
                }
            }
            #[cfg(not(unix))]
            let _ = fd;
        }
        crate::executor::ChildCwdStamp::Unstamped => {}
    }
    process.env_clear();
    if !clean_env {
        apply_exported_environment(&mut process, env_vars);
        crate::executor::path::apply_required_windows_child_environment(&mut process, env_vars);
        // rubash#3310: GNU builtins/exec.def:193-201 — `exec` replaces
        // the shell, so adjust_shell_level(-1) runs before
        // maybe_make_export_env (variables.c:848-890), unless this is
        // `exec -c` (cleanenv, handled by the enclosing `if`) or the
        // builtin runs inside a `( )` subshell (SUBSHELL_PAREN: the
        // exec'd program takes the subshell's place, so the level
        // stands). The stamp is unconditional inside this arm: GNU
        // binds SHLVL even when it was absent, unparseable, or
        // unexported (adjust_shell_level binds + auto-exports), so
        // the child env gains the adjusted value rather than
        // inheriting the shell's live level. The shell's own SHLVL
        // is never touched — on a failed execve GNU restores it with
        // adjust_shell_level(1), which here is a no-op by
        // construction. Same arithmetic as the exec-replace tail's
        // exec_replace_adjusted_shlvl (external_inner.rs), but read
        // from env_vars directly: prefix temp assignments are
        // visible to the builtin (GNU: `SHLVL=9 exec ...` yields 8),
        // while the tail path must use its frozen dispatch snapshot.
        // Known gap: a pipeline element also carries the paren
        // latch (see the call sites), so it is skipped here while
        // GNU decrements it — see REPORT.md.
        if !in_subshell_paren {
            process.env("SHLVL", exec_decremented_shlvl(env_vars));
        }
    }
    // rubash#3219: an exec simulation born inside an in-process fork
    // region hands the child the region's recorded ulimit pairs —
    // GNU's exec'd image inherits the forked subshell's own rlimit
    // pair (see builtins/ulimit.rs emulated_limit_pairs). No-op when
    // no emulated-limit cells exist (every top-level exec).
    crate::builtins::ulimit::arm_emulated_limits(&mut process, env_vars);
    crate::executor::path::suppress_orphan_console(&mut process);
    process
}

/// GNU variables.c:848-890 `adjust_shell_level(-1)` for the exec
/// builtin's child environment: an absent, empty, or unparseable
/// SHLVL counts as 0, the level drops by 1, and clamps at 0. The
/// >= 1000 warning-and-reset-to-1 arm is not reproduced here — it
/// > is likewise absent from the sibling ports (initialize_shell_level,
/// > exec_replace_adjusted_shlvl), so a one-face warning would split
/// > the spelling; see REPORT.md.
fn exec_decremented_shlvl(env_vars: &crate::shell::var_table::VarTable) -> String {
    let current = env_vars
        .get("SHLVL")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0);
    current.saturating_sub(1).max(0).to_string()
}

fn apply_exported_environment(process: &mut Command, env_vars: &crate::shell::var_table::VarTable) {
    // GNU variables.c make_env_array_from_var_list: array and associative
    // variables never cross the child env boundary (rubash#534) — `exec
    // printenv A` must not see a storage-encoded array either. Rendered
    // from the structured flags, not the (write-behind) serialized string.
    let arrays = env_vars.marked_names(crate::executor::types::ARRAY_VARS);
    let assocs = env_vars.marked_names(crate::executor::types::ASSOC_VARS);
    let mut names = env_vars.marked_names(crate::executor::types::EXPORTED_VARS);
    names.sort();
    for name in names {
        if arrays.iter().any(|n| n == &name) || assocs.iter().any(|n| n == &name) {
            continue;
        }
        if let Some(value) = env_vars.get(&name) {
            // rubash#3965: the exec'd program is a foreign child, so this
            // is an external boundary exactly like the spawn arms —
            // stored raw-byte marker pairs decode here
            // (env_value_to_os_string); passing the stored spelling
            // through would leak U+E000/U+E100 into the child's
            // environment block.
            process.env(
                &name,
                crate::executor::substitution_metadata::env_value_to_os_string(value),
            );
        }
    }
}

pub(super) fn run_printenv_fallback<W>(
    names: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    clean_env: bool,
    in_subshell_paren: bool,
    stdout: &mut W,
) -> io::Result<i32>
where
    W: Write,
{
    if clean_env {
        return Ok(if names.is_empty() {
            EXECUTION_SUCCESS
        } else {
            1
        });
    }

    // rubash#3310: the emulation stands in for the exec'd printenv
    // image, so it reports the same adjusted SHLVL the spawn path
    // stamps (exec.def:200, variables.c:848-890) — including when
    // SHLVL was absent or unexported, which adjust_shell_level binds
    // and auto-exports into the child env.
    let adjusted_shlvl = (!in_subshell_paren).then(|| exec_decremented_shlvl(env_vars));

    let exported = env_vars.marked_names(EXPORTED_VARS);
    // GNU variables.c make_env_array_from_var_list: array and associative
    // variables never cross the child env boundary (rubash#534) — the
    // internal printenv emulation must mirror the real spawn path.
    let arrays = env_vars.marked_names(crate::executor::types::ARRAY_VARS);
    let assocs = env_vars.marked_names(crate::executor::types::ASSOC_VARS);
    let mut exported: Vec<String> = exported
        .into_iter()
        .filter(|name| !arrays.iter().any(|n| n == name) && !assocs.iter().any(|n| n == name))
        .collect();
    if adjusted_shlvl.is_some()
        && !exported.iter().any(|name| name == "SHLVL")
        && !arrays.iter().any(|name| name == "SHLVL")
        && !assocs.iter().any(|name| name == "SHLVL")
    {
        exported.push("SHLVL".to_string());
    }
    if names.is_empty() {
        let mut exported = exported;
        exported.sort();
        for name in exported {
            if name == "SHLVL" {
                if let Some(adjusted) = &adjusted_shlvl {
                    writeln!(stdout, "SHLVL={adjusted}")?;
                    continue;
                }
            }
            if let Some(value) = env_vars.get(&name) {
                writeln!(stdout, "{name}={value}")?;
            }
        }
        return Ok(EXECUTION_SUCCESS);
    }

    let mut found_all = true;
    for name in names {
        if name == "SHLVL" {
            if let Some(adjusted) = &adjusted_shlvl {
                writeln!(stdout, "{adjusted}")?;
                continue;
            }
        }
        if exported.iter().any(|exported_name| exported_name == name) {
            if let Some(value) = env_vars.get(name) {
                writeln!(stdout, "{value}")?;
                continue;
            }
        }
        found_all = false;
    }

    Ok(if found_all { EXECUTION_SUCCESS } else { 1 })
}

fn write_usage<W>(stderr: &mut W) -> io::Result<()>
where
    W: Write,
{
    writeln!(
        stderr,
        "exec: usage: exec [-cl] [-a name] [command [argument ...]] [redirection ...]"
    )
}
