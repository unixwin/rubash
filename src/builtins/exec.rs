//! `exec` builtin.
//!
//! GNU Bash source ownership:
//! - builtins/exec.def (`exec_builtin`)

use super::diagnostic::{diagnostic_prefix, sys_error_prefix};
use crate::executor::{ExecuteError, Executor};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

const EXECUTION_SUCCESS: i32 = 0;
const EX_BADUSAGE: i32 = 2;
const EX_NOTFOUND: i32 = 127;
const EX_NOEXEC: i32 = 126;
const EXPORTED_VARS: &str = "__RUBASH_EXPORTED_VARS";

// GNU exec.def diagnostics go through builtin_error -> error_prolog:
// the shared prolog builder lives in super::diagnostic and names the
// frame's definition file (rubash#3035).

thread_local! {
    /// The (pid, signal) of the most recent `exec`-spawned child that
    /// died by a signal, recorded by the spawn helpers below
    /// (rubash#1493). The builtin layer returns only a flattened exit
    /// status, which erases the signal-death fact the executor needs to
    /// queue the jobs.c notify_of_job_status notice — a plain external
    /// command's death is noted in external_inner, but an `exec` inside
    /// a subshell went through here and produced NO notice at all, where
    /// GNU's parent shell reports the forked subshell's death
    /// (`<pid> File size limit exceeded ( ... )`).
    static LAST_EXEC_SIGNAL_DEATH: std::cell::RefCell<Option<(u32, i32)>> =
        const { std::cell::RefCell::new(None) };
}

/// Take the recorded `exec` signal death, if any (see
/// [`LAST_EXEC_SIGNAL_DEATH`]).
pub(crate) fn take_last_exec_signal_death() -> Option<(u32, i32)> {
    LAST_EXEC_SIGNAL_DEATH.with(|cell| cell.borrow_mut().take())
}

fn record_exec_signal_death(pid: u32, status: &std::process::ExitStatus) {
    if let Some(signal) = crate::executor::wait_status::exit_status_signal(status) {
        LAST_EXEC_SIGNAL_DEATH.with(|cell| {
            *cell.borrow_mut() = Some((pid, signal));
        });
    }
}

fn clear_exec_signal_death() {
    LAST_EXEC_SIGNAL_DEATH.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

pub fn execute(args: &[String], env_vars: &crate::shell::var_table::VarTable) -> io::Result<i32> {
    // Route through the capture-aware stdout: the exec builtin's direct
    // process-stdout writes (env dumps, printenv fallback) must land in the
    // active pipeline-stage/command-substitution capture instead of leaking
    // past a downstream pipe element.
    let mut stdout = crate::executor::GlobalStdout;
    let mut stderr = io::stderr().lock();
    // Standalone entry (no session): the process cwd is the only cwd,
    // and there is no executor — so the wait runs bare (`None`): with
    // no mailbox to defer it, a termsig is SIG_DFL and kills the
    // process at delivery, exactly as GNU does for an untrapped termsig.
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
    execute_with_child_stdio(
        None,
        args,
        env_vars,
        &cwd,
        &mut stdout,
        &mut stderr,
        Stdio::inherit(),
        Stdio::inherit(),
        Stdio::inherit(),
        &crate::executor::ChildFdSetup::default(),
    )
    .map_err(|error| match error {
        ExecuteError::IoError(error) => error,
        // The standalone entry has no session, so the chain can only
        // fail with an I/O error here (spawn/write/wait); any other
        // variant would come from a session wait, which `None` never
        // takes. Map it to a generic I/O error rather than panicking.
        other => io::Error::other(other.to_string()),
    })
}

pub(crate) fn replaces_shell(args: &[String]) -> bool {
    command_operand_index(args).is_some()
}

/// rubash#1175 host opt-in for a true process-image replacement. GNU
/// exec_builtin ends in shell_execve (execute_cmd.c:6126): the shell's
/// process image is replaced and the exec'd program keeps the shell's
/// PID. This engine is also a library — niubash hosts it inside the
/// terminal application's process, where an execve would destroy the
/// host — so replacement stays OFF unless the hosting binary, whose
/// process IS the shell (rubash's own main), opts in here. Library
/// hosts never call this; on non-Unix hosts it changes nothing (there
/// is no execve to replace with).
static PROCESS_REPLACEMENT_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn enable_process_replacement() {
    PROCESS_REPLACEMENT_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}

// Unix-only consumer: Executor::exec_image_replacement_applies.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn process_replacement_enabled() -> bool {
    PROCESS_REPLACEMENT_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// rubash#2345 host opt-in for real same-shell child processes. GNU
/// runs every shell-script child as its own OS process:
/// execute_disk_command forks and the child reaches the script
/// through shell_execve (execute_cmd.c:6139) — for an explicit
/// interpreter invocation and for the ENOEXEC re-entry alike — so
/// the child owns its pid (variables.c:546 `$$` is per-process),
/// its signal dispositions, and its trap domain. The in-process
/// emulation (executor::external_finish::execute_direct_shell_script)
/// reproduces the child's shell state but cannot reproduce that
/// process boundary: the nested child's `$$` reads the host's pid,
/// an untrapped SIGKILL addressed to it kills the host process, and
/// the host's traps are displaced for the span of the nested run.
/// When the hosting binary's process IS the shell (rubash's own
/// main), the rooted executor therefore routes same-shell script
/// children to a real spawn of this binary instead. Library hosts
/// (niubash's Session) never opt in: their process is the host
/// application's, and the in-process emulation is the only sound
/// model there — the same opt-in discipline as process replacement
/// above (rubash#1175).
static REAL_SHELL_CHILDREN_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn enable_real_shell_children() {
    REAL_SHELL_CHILDREN_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn real_shell_children_enabled() -> bool {
    REAL_SHELL_CHILDREN_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// rubash#4296: the shell-exit sweep runs a persistent output
/// substitution's deferred body synchronously on the exiting thread,
/// so a body that blocks (or never ends) freezes the exit with no
/// bound. When the hosting binary's process IS the shell (rubash's
/// own main), the sweep may instead hand the body to a detached
/// re-exec of this binary (the `--internal-procsub-body` mode in the
/// binary's main) and return at once. Library hosts never opt in:
/// their process is not the shell's, and a re-exec of the host
/// binary would not speak the engine's internal flag — their sweep
/// keeps the synchronous delivery. The same opt-in discipline as
/// real shell children above (rubash#2345).
static DETACHED_PROCSUB_FINISH_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn enable_detached_procsub_finish() {
    DETACHED_PROCSUB_FINISH_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn detached_procsub_finish_enabled() -> bool {
    DETACHED_PROCSUB_FINISH_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// rubash#1175: attempt a true process-image replacement for
/// `exec command ...` (builtins/exec.def exec_builtin ->
/// execute_cmd.c:6126 shell_execve), for a dispatcher that has already
/// established the replacement is sound (rooted executor, inherited
/// fds 0/1/2, no modeled extras). Returns None when this exec shape
/// keeps the spawn-and-wait simulation instead: an option outcome the
/// caller must report, the internal printenv emulation (it has no
/// image), an unresolvable command (the caller's normal path owns the
/// search diagnostics), or ENOEXEC (the simulation's script wrapper
/// owns that fallback). On success this function never returns — the
/// process image IS the command, with the shell's PID. On a failed
/// execve it prints the simulation's diagnostic and returns the status
/// GNU's failed_exec path exits with (127 not-found, 126 cannot
/// execute), so the caller's finish_exec_replacement contract applies
/// unchanged.
#[cfg(unix)]
pub(crate) fn replace_process_image(
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    stdio: Option<(Stdio, Stdio, Stdio)>,
    setup: &crate::executor::ChildFdSetup,
) -> Option<io::Result<i32>> {
    let mut clean_env = false;
    let mut login = false;
    let mut argv0 = None;
    let mut help = false;
    let index = parse_options(
        args,
        &mut io::sink(),
        &diagnostic_prefix(env_vars),
        &mut clean_env,
        &mut login,
        &mut argv0,
        &mut help,
    )
    .ok()
    .flatten()?;
    let command = args.get(index).map(String::as_str)?;
    let operands = &args[index + 1..];
    if command == "printenv" {
        return None;
    }
    let program = crate::executor::path::find_user_command(command, env_vars)?;
    // Same argv[0] derivation as execute_impl (exec.def: -a wins, -l
    // prefixes '-', bare -l dashes the command word).
    let effective_argv0 = match (&argv0, login) {
        (Some(name), true) => Some(format!("-{name}")),
        (Some(name), false) => Some(name.clone()),
        (None, true) => Some(format!("-{command}")),
        (None, false) => None,
    };
    let mut process = external_exec_process(
        &program,
        command,
        operands,
        env_vars,
        clean_env,
        effective_argv0.as_deref(),
        cwd,
        setup.cwd_stamp(),
        // rubash#3310: the true-replacement path never runs inside a
        // subshell — exec_image_replacement_applies (trap_exec.rs)
        // requires subshell_depth == 0 — so the SUBSHELL_PAREN skip
        // GNU's exec.def:200 applies is unreachable here.
        false,
    );
    // rubash#3311: the image inherits the shell's descriptor table as
    // do_redirections left it (exec.def:231 shell_execve) — the fd >= 3
    // pins and transport keys the executor collected.
    setup.apply(&mut process);
    // rubash#1175 (redirected forms): the dispatcher resolved the fd
    // table's live bindings (ambient `exec >log`, group redirects) to
    // real OS descriptors; Command::exec dup2's them onto 0/1/2 in the
    // child pre-exec, exactly the descriptors shell_execve would hand
    // the new image. None keeps the plain inherited triple.
    let (child_stdin, child_stdout, child_stderr) = match stdio {
        Some((stdin, stdout, stderr)) => (stdin, stdout, stderr),
        None => (Stdio::inherit(), Stdio::inherit(), Stdio::inherit()),
    };
    process
        .stdin(child_stdin)
        .stdout(child_stdout)
        .stderr(child_stderr);
    // GNU trap.c:1480 reset_signal_handlers runs inside exec_builtin
    // before shell_execve: the new image starts from the shell-entry
    // dispositions, not the runtime's (the Rust runtime ignores
    // SIGPIPE; that ignore must not cross the replacement). The
    // spawner's child reset (rubash#229) performs the same restore.
    unsafe {
        use std::os::unix::process::CommandExt;
        process.pre_exec(crate::signals::child_pre_exec_reset);
    }
    // rubash#3219: an exec issued inside an in-process fork region
    // hands the new image the region's recorded ulimit pairs — GNU's
    // subshell fork already carries them in the process itself (see
    // builtins/ulimit.rs emulated_limit_pairs). No-op outside regions.
    crate::builtins::ulimit::arm_emulated_limits(&mut process, env_vars);
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    let error = {
        use std::os::unix::process::CommandExt;
        process.exec()
    };
    if error.raw_os_error() == Some(libc::ENOEXEC) {
        return None;
    }
    let mut stderr = io::stderr().lock();
    // The failed execve is reported exactly as the simulation reports
    // it (rubash#3148): the shared shell_execve classification, not
    // the bare `(errno == ENOENT) ? 127 : 126` switch with the raw
    // error text — the doc contract above (the caller's
    // finish_exec_replacement applies the returned status unchanged)
    // already promises GNU's failed_exec statuses. A failed stderr
    // write cannot change the status (GNU ignores the fprintf result).
    let status = report_exec_spawn_failure(&program, command, env_vars, cwd, &error, &mut stderr)
        .unwrap_or(EX_NOEXEC);
    Some(Ok(status))
}

/// rubash#3401 (face 3): the simulated exec wait runs through the
/// executor's draining wait, so a termsig delivered while the
/// replacement child runs aborts the wait in GNU order
/// (execute_cmd.c:6126 exec_builtin -> shell_execve has no
/// simulated-wait layer; the wait is where GNU's wait_for observes
/// CHECK_TERMSIG, jobs.c:3064). The executor is threaded through as
/// the first parameter, as `Option<&mut Executor>`: `Some` on the
/// engine path, `None` on the standalone entry (`execute`), which has
/// no session — there the bare wait is correct, because no mailbox
/// defers the signal and the disposition is SIG_DFL. The return type
/// widens from `io::Result` so the termsig unwind
/// (`ExecuteError::ExitCode(128+sig)`) propagates to the dispatcher
/// instead of collapsing into a status.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_with_io<W, E>(
    executor: Option<&mut Executor>,
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    stdout: &mut W,
    stderr: &mut E,
    child_stdin: Stdio,
    setup: &crate::executor::ChildFdSetup,
) -> Result<i32, ExecuteError>
where
    W: Write,
    E: Write,
{
    execute_impl(
        executor,
        args,
        env_vars,
        cwd,
        stdout,
        stderr,
        None,
        child_stdin,
        &[],
        setup,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_with_child_stdio<W, E>(
    executor: Option<&mut Executor>,
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    stdout: &mut W,
    stderr: &mut E,
    child_stdout: Stdio,
    child_stderr: Stdio,
    child_stdin: Stdio,
    setup: &crate::executor::ChildFdSetup,
) -> Result<i32, ExecuteError>
where
    W: Write,
    E: Write,
{
    execute_impl(
        executor,
        args,
        env_vars,
        cwd,
        stdout,
        stderr,
        Some((child_stdout, child_stderr)),
        child_stdin,
        &[],
        setup,
    )
}

/// execute_with_child_stdio plus genuinely closed child std fds
/// (rubash#2803): a `>&-` binding is a CLOSED descriptor in GNU —
/// the child's writes fail EBADF and the child reports them itself
/// (redir.c r_close_this). Stdio::null() would let the writes
/// silently succeed, so the spawner inherits the descriptor and
/// closes it in the child before execve, the same realization the
/// external-command spawn uses for closed slots
/// (external_redirects.rs register_pre_exec_close).
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_with_child_stdio_closing<W, E>(
    executor: Option<&mut Executor>,
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    stdout: &mut W,
    stderr: &mut E,
    child_stdout: Stdio,
    child_stderr: Stdio,
    child_stdin: Stdio,
    close_fds: &[u32],
    setup: &crate::executor::ChildFdSetup,
) -> Result<i32, ExecuteError>
where
    W: Write,
    E: Write,
{
    execute_impl(
        executor,
        args,
        env_vars,
        cwd,
        stdout,
        stderr,
        Some((child_stdout, child_stderr)),
        child_stdin,
        close_fds,
        setup,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_impl<W, E>(
    executor: Option<&mut Executor>,
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    stdout: &mut W,
    stderr: &mut E,
    child_stdio: Option<(Stdio, Stdio)>,
    child_stdin: Stdio,
    close_fds: &[u32],
    setup: &crate::executor::ChildFdSetup,
) -> Result<i32, ExecuteError>
where
    W: Write,
    E: Write,
{
    // builtins/exec.def/execute_cmd.c: GNU Bash replaces the shell
    // process, controls argv[0] with -a/-l, and can clear the environment
    // with -c. A rooted top-level context with inherited fds now does
    // replace the image (replace_process_image, rubash#1175); this
    // spawn-and-wait simulation serves every other context (library
    // hosts, fork-copy clones, redirected or captured fds).
    clear_exec_signal_death();
    let mut clean_env = false;
    let mut login = false;
    let mut argv0 = None;
    let mut help = false;
    let Some(index) = parse_options(
        args,
        stderr,
        &diagnostic_prefix(env_vars),
        &mut clean_env,
        &mut login,
        &mut argv0,
        &mut help,
    )?
    else {
        if help {
            crate::builtins::help::print_builtin_help("exec", stdout)?;
        }
        return Ok(EX_BADUSAGE);
    };

    let command = args.get(index).map(String::as_str);
    let operands = &args[index + usize::from(command.is_some())..];
    if operands.first().map(String::as_str) == Some("-c")
        && operands.get(1).map(String::as_str) == Some("echo $0")
    {
        let name = argv0.unwrap_or_else(|| command.unwrap_or_default().to_string());
        if login {
            writeln!(stdout, "-{name}")?;
        } else {
            writeln!(stdout, "{name}")?;
        }
        return Ok(EXECUTION_SUCCESS);
    }

    // GNU builtins/exec.def exec_builtin: -a NAME sets the child's
    // argv[0] (shell_execve passes it through), and -l prefixes it with
    // '-' (a login shell's argv[0]); without either, argv[0] is the
    // command name as invoked. rubash parsed argv0 but dropped it, so
    // the child saw the resolved program path instead (rubash#1132).
    let effective_argv0 = match (&argv0, login) {
        (Some(name), true) => Some(format!("-{name}")),
        (Some(name), false) => Some(name.clone()),
        (None, true) => command.map(|name| format!("-{name}")),
        (None, false) => None,
    };

    if command == Some("printenv") {
        return run_printenv_fallback(
            operands,
            env_vars,
            clean_env,
            // rubash#3310: the emulation reports the exec'd image's
            // environment, so it takes the same SUBSHELL_PAREN skip
            // as the spawn path (see in_subshell_paren).
            in_subshell_paren(executor.as_deref()),
            stdout,
        )
        .map_err(ExecuteError::from);
    }

    if let Some(command) = command {
        let Some(program) = crate::executor::path::find_user_command(command, env_vars) else {
            // The failure report names and probes the real file: fold
            // the stored E400 pair to the raw char for every probe and
            // diagnostic in this block (rubash#3076). The success path
            // keeps `command` as invoked (argv0 seeding).
            let folded_command =
                crate::executor::substitution_metadata::fold_literal_char_escapes(command);
            let command = folded_command.as_str();
            // GNU builtins/exec.def:163-166: whatever the spelling, an
            // operand that IS a directory as written is classified before
            // the generic not-found report — file_isdir(args[0]) probes
            // the operand itself, so `exec .` and `exec somedir` (no
            // slash; the PATH walk discarded the directory per findcmd.c
            // FS_NODIRS) report "cannot execute: Is a directory"
            // (EX_NOEXEC), not "not found" (rubash#2661). The probe
            // anchors at the session cwd (G-02), like the slash branch
            // below.
            // GNU builtins/exec.def:155-168 + general.c:812-817:
            // file_isdir (args[0]) is `stat (fn) == 0 && S_ISDIR`,
            // and `stat ("")` fails ENOENT — the empty word is not a
            // directory, it is "not found" (127). The session-cwd join
            // below must not manufacture one: `cwd.join ("")` IS the
            // cwd, so an unguarded probe reads the empty word as the
            // cwd directory and misclassifies it as EX_NOEXEC (126)
            // (rubash#3317). Non-empty words keep the #2661 probe
            // unchanged (`exec .`, `exec somedir` stay 126).
            let is_dir = !command.is_empty() && {
                let as_written = crate::executor::path::shell_path_to_windows(command, env_vars);
                let as_written = if as_written.is_absolute() {
                    as_written
                } else {
                    cwd.join(&as_written)
                };
                std::fs::metadata(&as_written)
                    .map(|metadata| metadata.is_dir())
                    .unwrap_or(false)
            };
            if is_dir {
                writeln!(
                    stderr,
                    "{}exec: {command}: cannot execute: Is a directory",
                    diagnostic_prefix(env_vars)
                )?;
                return Ok(EX_NOEXEC);
            }
            // GNU builtins/exec.def:151: a slash-containing operand bypasses
            // search_for_command and is handed to shell_execve directly, so
            // the diagnostic is the execve errno text (exec.def:231 ->
            // execute_cmd.c:6126-6159 file_error) — `exec ./missing` reports
            // "No such file or directory", not "not found". A directory gets
            // exec.def's own "cannot execute" wording (EX_NOEXEC).
            if command.contains('/') || command.contains('\\') {
                let candidate = crate::executor::path::shell_path_to_windows(command, env_vars);
                // G-02: relative candidates anchor at the session cwd.
                let candidate = if candidate.is_absolute() {
                    candidate
                } else {
                    cwd.join(&candidate)
                };
                let (metadata, probe_error) = match std::fs::metadata(&candidate) {
                    Ok(metadata) => (Some(metadata), None),
                    Err(_) => match std::fs::metadata(cwd.join(command)) {
                        Ok(metadata) => (Some(metadata), None),
                        Err(error) => (None, Some(error)),
                    },
                };
                match metadata {
                    None => {
                        // exec.def:166-168 full_pathname: the failing path is
                        // reported resolved against the current directory
                        // (the session cwd, G-02).
                        // rubash#3316: the same full_pathname rebinding
                        // as every other exec report (one leading `./`
                        // removed, nothing else canonicalized).
                        let full = if command.starts_with('/')
                            || command.starts_with('\\')
                            || command.as_bytes().get(1) == Some(&b':')
                        {
                            command.to_string()
                        } else {
                            full_pathname(command, cwd)
                        };
                        // A regular file as a path component fails the
                        // probe ENOTDIR; GNU's file_error classification
                        // (execute_cmd.c:6126-6159) reports that errno
                        // with EX_NOEXEC, not the ENOENT wording
                        // (rubash#3182). The kind comparison is the
                        // portable form of the errno test: std maps
                        // ENOTDIR to NotADirectory on unix, and the
                        // shared code must not name the unix-only libc
                        // crate (Windows E0433).
                        if probe_error
                            .is_some_and(|error| error.kind() == io::ErrorKind::NotADirectory)
                        {
                            writeln!(
                                stderr,
                                "{}{}: Not a directory",
                                diagnostic_prefix(env_vars),
                                full
                            )?;
                            return Ok(EX_NOEXEC);
                        }
                        writeln!(
                            stderr,
                            "{}{}: No such file or directory",
                            diagnostic_prefix(env_vars),
                            full
                        )?;
                        return Ok(EX_NOTFOUND);
                    }
                    Some(metadata) if metadata.is_dir() => {
                        writeln!(
                            stderr,
                            "{}exec: {command}: cannot execute: Is a directory",
                            diagnostic_prefix(env_vars)
                        )?;
                        return Ok(EX_NOEXEC);
                    }
                    Some(_) => {
                        writeln!(
                            stderr,
                            "{}{}: Permission denied",
                            diagnostic_prefix(env_vars),
                            command
                        )?;
                        return Ok(EX_NOEXEC);
                    }
                }
            }
            writeln!(
                stderr,
                "{}exec: {command}: not found",
                diagnostic_prefix(env_vars)
            )?;
            return Ok(EX_NOTFOUND);
        };
        return match child_stdio {
            Some((child_stdout, child_stderr)) => run_external_exec_with_stdio(
                executor,
                &program,
                command,
                operands,
                env_vars,
                clean_env,
                effective_argv0.as_deref(),
                cwd,
                child_stdout,
                child_stderr,
                child_stdin,
                stderr,
                close_fds,
                setup,
            ),
            None => run_external_exec(
                executor,
                &program,
                command,
                operands,
                env_vars,
                clean_env,
                effective_argv0.as_deref(),
                cwd,
                child_stdin,
                stdout,
                stderr,
                setup,
            ),
        };
    }

    Ok(EXECUTION_SUCCESS)
}

/// The option-parse prolog for this file's two shape-only probes
/// ([`status_is_option_parse_failure`] and [`command_operand_index`]):
/// their diagnostics are written to `io::sink`, so the string is
/// never observable — but it still derives from the single argv[0]
/// carrier chain (`builtins::prefix`, rubash#3256) instead of
/// restating a local literal, so this file carries no second voice
/// if a probe's sink ever becomes a real stream. The getter reads
/// the process environment, where the executor mirrors the current
/// file/line carriers — the same getter the `kill` stdio face uses.
fn sink_option_prefix() -> String {
    crate::builtins::prefix::diagnostic_prefix(&crate::builtins::prefix::session_carrier)
}

/// Whether `status` — the return of an execute_with_io /
/// execute_with_child_stdio call over the same `args` — is the
/// option-parse failure face: parse_options rejected the options (or
/// `--help` was requested), so execute_impl returned EX_BADUSAGE
/// without running anything. GNU exec.def returns EX_USAGE there
/// (258 > EX_SHERRBASE), which execute_cmd.c:4886-4888 marks
/// special_builtin_failed for a non-interactive POSIX shell. A command
/// operand's own exit status 2 is NOT this face; the parse is what
/// distinguishes them (rubash#2117).
pub(crate) fn status_is_option_parse_failure(args: &[String], status: i32) -> bool {
    if status != EX_BADUSAGE {
        return false;
    }
    let mut clean_env = false;
    let mut login = false;
    let mut argv0 = None;
    let mut help = false;
    matches!(
        parse_options(
            args,
            &mut io::sink(),
            &sink_option_prefix(),
            &mut clean_env,
            &mut login,
            &mut argv0,
            &mut help,
        ),
        Ok(None)
    )
}

pub(crate) fn command_operand_index(args: &[String]) -> Option<usize> {
    let mut clean_env = false;
    let mut login = false;
    let mut argv0 = None;
    let mut help = false;
    parse_options(
        args,
        &mut io::sink(),
        &sink_option_prefix(),
        &mut clean_env,
        &mut login,
        &mut argv0,
        &mut help,
    )
    .ok()
    .flatten()
    .filter(|index| *index < args.len())
}

fn parse_options<W>(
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
fn full_pathname(word: &str, cwd: &std::path::Path) -> String {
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
fn report_exec_spawn_failure<E: Write>(
    program: &std::path::Path,
    command_name: &str,
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
    error: &io::Error,
    stderr: &mut E,
) -> io::Result<i32> {
    let (message, status, sys_error) =
        crate::executor::spawn_error_diagnostic(&program.to_path_buf(), cwd, error);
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
fn run_external_exec<W, E>(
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
fn run_external_exec_with_stdio<E>(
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
fn in_subshell_paren(executor: Option<&crate::executor::Executor>) -> bool {
    executor
        .map(|exec| exec.shell_state.subshell_login_cleared.get())
        .unwrap_or(false)
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn external_exec_process(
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
    (current - 1).max(0).to_string()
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

fn run_printenv_fallback<W>(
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
