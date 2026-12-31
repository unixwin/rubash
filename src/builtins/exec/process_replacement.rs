//! Host opt-in flags and Unix process-image replacement for `exec`.

#[cfg(unix)]
use super::*;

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

/// niubash#1517 host opt-in for concurrent shell writers in a pipeline.
/// GNU forks every pipeline element before it waits for one
/// (execute_cmd.c:2620 execute_pipeline). A compound writer in front of a
/// reader that runs in this shell gets the same from a respawn of this
/// binary, so an endless writer ends with its reader. A host may opt in if
/// its binary accepts `-c` and the internal respawn markers. This is separate
/// from real shell children above (rubash#2345), which also decides how
/// scripts run: a host such as niubash takes this one without that.
static PIPELINE_SHELL_WRITERS_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn enable_pipeline_shell_writers() {
    PIPELINE_SHELL_WRITERS_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn pipeline_shell_writers_enabled() -> bool {
    PIPELINE_SHELL_WRITERS_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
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
