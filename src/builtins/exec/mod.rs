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

mod spawn_and_options;
#[cfg(unix)]
use spawn_and_options::{external_exec_process, report_exec_spawn_failure};
use spawn_and_options::{
    full_pathname, in_subshell_paren, parse_options, run_external_exec,
    run_external_exec_with_stdio, run_printenv_fallback,
};
