//! Option parsing, target path resolution, external process spawning, and environment helpers for `exec`.

use super::*;

mod process;

use process::write_usage;
pub(super) use process::{external_exec_process, in_subshell_paren, run_printenv_fallback};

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
pub(super) fn exec_target_word(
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
    setup.apply(&mut process, clean_env);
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
    setup.apply(&mut process, clean_env);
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
