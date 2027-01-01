use super::super::*;

/// Whether the drivers' direct --rcfile call should run: false when
/// run_startup_files already sourced this exact file (recorded in
/// __RUBASH_SOURCED_RC) — without this, interactive shells source
/// --rcfile twice (issue312 gate test).
///
/// GNU shell.c run_startup_files (shell.c:1156-1245): the file named
/// by --init-file/--rcfile (bashrc_file) is executed by exactly one
/// arm — execute_bashrc_file, reached only by an interactive,
/// non-login, non-posix shell invoked as bash with no_rc clear
/// (shell.c:1235-1237). Every other shape closes the door: a
/// non-interactive shell returns right after the $BASH_ENV step
/// (shell.c:1214-1221), a login shell bumps no_rc and reads the
/// profile chain instead (shell.c:1196-1206, 1223-1233), --norc sets
/// no_rc at parse time, and the sh/posix arms read $ENV
/// (shell.c:1238-1245). The direct run survives only for the shapes
/// where that one arm applies but the chain could not record the
/// file — an empty HOME empties the chain's file list — and must not
/// reopen any of the four closed doors (rubash#2436; the interactive
/// $ENV-arm door was rubash#2412).
pub(super) fn init_file_needs_direct_run(executor: &Executor, init_file: &str) -> bool {
    if executor.get_env("__RUBASH_SOURCED_RC") == Some(init_file) {
        return false;
    }
    if !own_interactive_shell() {
        return false;
    }
    if own_login_shell() {
        return false;
    }
    if executor.get_env("__RUBASH_NO_RC") == Some("1") {
        return false;
    }
    if own_act_like_sh() || executor.shell_option_enabled("posix") {
        return false;
    }
    true
}

/// rubash#3254: the driver-time diagnostic name — GNU error.c:90-120
/// `get_name_for_error` at the point the debugger / startup-file
/// diagnostic fires: `dollar_vars[0]` as currently bound. The `-c`
/// and script arms rebind `BASH_ARGV0` before the drivers run (the
/// `-c` `$0` operand, the script name as spelled — shell.c:1613), so
/// it is read from the executor, not from the invocation name: an
/// imported `BASH_ARGV0` has applied by now (variables.c set_argv0)
/// and a script's `$0` wins over it (probed: `BASH_ARGV0=custom`
/// still prints the script path for `--debugger script.sh`, and
/// `custom:` for `--debugger -c 'echo hi'`). Presence-based, so an
/// empty `$0` stays empty (#3355); only a genuinely absent name falls
/// back to the invocation shell name, then PROGRAM.
fn driver_error_name(executor: &Executor) -> String {
    if let Some(name) = executor.get_env("BASH_ARGV0") {
        return name.to_string();
    }
    executor
        .get_env("__RUBASH_SHELL_NAME")
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "bash".to_string())
}

/// GNU shell.c:1547 start_debugger: run the bashdb starter file once before
/// any user command (-c string, script, or stdin script — never a bare
/// interactive shell, shell.c:795's `reading_shell_script ||
/// interactive_shell == 0` gate). GNU bakes one configure-time starter path
/// (DEBUGGER_START_FILE); we cannot know the host bash's prefix, so the
/// search is `BASHDB_START_FILE` (documented seam for hosts whose prefix
/// differs — Termux, custom --prefix builds) then the two conventional
/// install locations. On a total miss GNU warns internally and clears
/// debugging_mode (shell.c:1559-1561); the flag itself never sets extdebug —
/// bashdb's own init does, which the sourced file performs here through the
/// normal shopt path.
pub(super) fn start_debugger(executor: &mut Executor) {
    if executor.get_env("__RUBASH_DEBUGGER_ATTEMPTED").is_some() {
        return;
    }
    executor.set_env("__RUBASH_DEBUGGER_ATTEMPTED", "1");
    let mut candidates: Vec<String> = vec![
        "/usr/local/share/bashdb/bashdb-main.inc".to_string(),
        "/usr/share/bashdb/bashdb-main.inc".to_string(),
    ];
    if let Some(over) = executor.get_env("BASHDB_START_FILE") {
        candidates.insert(0, over.to_string());
    }
    let starter = candidates
        .iter()
        .find(|path| std::fs::metadata(executor.resolve_shell_path(path)).is_ok())
        .cloned();
    match starter {
        Some(path) => {
            let _ = run_init_file(executor, &path);
        }
        None => {
            // GNU force_execute_file reports the open failure with the
            // baked path, then start_debugger warns internally
            // (shell.c:1556-1561) and drops the mode; errexit stays
            // suppressed for the attempt (shell.c:1551-1553).
            // rubash#3254: both lines carry the driver-time name
            // (see driver_error_name), not the literal this used
            // to print.
            let name = driver_error_name(executor);
            eprintln!("{name}: {}: No such file or directory", candidates[0]);
            eprintln!("{name}: warning: cannot start debugger; debugging mode disabled");
            // shell.c:1560-1565 start_debugger drops debugging_mode,
            // resets both trace flags and republishes both option lists.
            executor.set_env("__RUBASH_DEBUGGER_MODE", "0");
            executor.set_shopt_option("extdebug", false);
        }
    }
}

pub(super) fn run_init_file(executor: &mut Executor, init_file: &str) -> i32 {
    let path = executor.resolve_shell_path(init_file);
    // GNU builtins/evalfile.c:133-138 _evalfile: the fstat'd descriptor
    // is checked for S_ISDIR before any read and reported as `%s: is a
    // directory` (internal_error). Windows refuses to open a directory
    // for reading at all (PermissionDenied), so test the file type first
    // to keep GNU's text instead of the open error's.
    if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
        eprintln!("rubash: {init_file}: is a directory");
        return 1;
    }
    let contents = match rubash::script_driver::read_script_bytes(&path) {
        Ok(contents) => contents,
        // GNU shell.c run_startup_files sources every startup file through
        // builtins/evalfile.c:339 maybe_execute_file, whose flags carry
        // FEVAL_ENOENTOK: a file that does not exist is skipped without a
        // diagnostic (evalfile.c:120 `if (((flags & FEVAL_ENOENTOK) == 0)
        // || errno != ENOENT) file_error (filename);`) and the call returns
        // 0 (evalfile.c:130). Every other open failure (EACCES, ...) is
        // still reported (rubash#3457).
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(e) => {
            // rubash#3254: the driver-time name (see
            // driver_error_name). NOTE: GNU stays silent when a
            // startup file cannot be opened (shell.c run_startup_files
            // / maybe_execute_file); whether this diagnostic should
            // fire at all is a separate divergence, not this ticket —
            // only the name is fixed here.
            eprintln!(
                "{}: {}: {}",
                driver_error_name(executor),
                init_file,
                rubash::posix_errors::message(&e)
            );
            return 1;
        }
    };
    // GNU runs the startup files before the reader-phase `interactive` flag
    // applies (gdb on WSL GNU 5.3.0: exit_builtin inside a --rcfile sees
    // interactive=0 while interactive_shell=1), so builtins/exit.def:59-62
    // does not echo "exit" for an rcfile exit. The marker suppresses only
    // that echo; everything else interactive (expansion flags, $-) is
    // unaffected (rubash#297).
    executor.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
    // GNU shell.c run_startup_files sources the startup files
    // (maybe_execute_file -> source_file): while one runs, the file IS
    // the input stream (error.c:300-316 yy_input_name) and a top-level
    // `return` is legal. The direct whole-file run below set neither
    // marker, so diagnostics fell back to the invocation's `-c` stream
    // name (`bash: -c: line 1:` for a bad rcfile) and a startup file's
    // `return` — e.g. /etc/bash.bashrc's `[ -z "$PS1" ] && return`
    // guard — errored as if typed at top level (rubash#1161). Establish
    // the sourced-file context for the run and restore the caller's
    // afterwards.
    let old_in_source = executor.get_env("__RUBASH_IN_SOURCE").map(str::to_string);
    let old_script_name = executor.get_env("__RUBASH_SCRIPT_NAME").map(str::to_string);
    executor.set_env("__RUBASH_IN_SOURCE", "1");
    executor.set_env("__RUBASH_SCRIPT_NAME", init_file);
    // Drop any stale parse latch so the check below reflects THIS file.
    let _ = executor.take_parse_error();
    let status = run_source(executor, &contents, false);
    // GNU evalstring.c:585-606 (parse_and_execute): a syntax error in a
    // startup file aborts the rest of THAT file and returns EX_BADUSAGE as
    // an ordinary value — the shell prints the diagnostic and keeps
    // starting (verified WSL GNU 5.3.20: `bash --rcfile bad.rc -i -c 'echo
    // AFTER'` prints the error, runs AFTER, exits 0). The flagged ExitCode
    // is the reader-discard jump, not jump_to_top_level — consume it like
    // the `source` builtin's arm (builtins/source/execution.rs) so a broken
    // rc cannot end startup (rubash#1158). A real `exit` carries no parse
    // flag and still propagates (rubash#297).
    if executor.take_parse_error() {
        executor.take_exit_jump_pending();
    }
    match old_script_name {
        Some(value) => executor.set_env("__RUBASH_SCRIPT_NAME", &value),
        None => executor.remove_env("__RUBASH_SCRIPT_NAME"),
    }
    match old_in_source {
        Some(value) => executor.set_env("__RUBASH_IN_SOURCE", &value),
        None => executor.remove_env("__RUBASH_IN_SOURCE"),
    }
    executor.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
    status
}

/// GNU shell.c:722 run_startup_files: the login/interactive startup chain.
/// A login shell sources /etc/profile then the first existing personal
/// profile (rubash#487); a non-login interactive shell sources
/// ~/.bashrc + ~/.niubashrc — no system rc: execute_bashrc_file
/// (shell.c:1130-1141) reads SYS_BASHRC only under `#ifdef SYS_BASHRC`,
/// which the baseline build leaves undefined (config-top.h:95), so
/// /etc/bash.bashrc never runs (rubash#2536; --rcfile replaces the
/// personal rc slot entirely; rubash#1158's .niubashrc sibling is the
/// owner-decided compatible-reading extension). A login shell NEVER takes
/// the rc branch (shell.c:1833 if/else), so `bash -lc` reads profiles
/// only, and `bash -l -i` reads profiles only.
///
/// The login chain is a Unix requirement (getty/ssh/chsh login shells must
/// inherit the system environment; macOS shares the same
/// /etc/profile → ~/.bash_profile chain), so it stays `not(windows)`: on
/// Windows there is no real login concept, -l/--login is accepted, and the
/// branch sources nothing — the pre-existing no-regression behavior. The
/// non-login interactive rc branch instead runs on every platform
/// (rubash#1158: `niu -i` ignored ~/.bashrc because this whole function
/// was cfg-gated out on Windows). `--noprofile` / `--norc` inhibit their
/// respective branches.
///
/// rubash#2129: WHICH branch runs is decided by this process's own
/// invocation shape (the OWN_* statics: own argv `-i`/`-l`, the argv[0]
/// `-` mark, the no-operand tty pair) — never by the inherited
/// `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL` env carriers — and a
/// respawned internal child (RESPAWNED_CHILD) runs no branch at all,
/// $BASH_ENV included.
///
/// Returns Some(exit_status) when a startup file executed `exit`
/// (rubash#297: nothing after a startup-file exit runs) — the caller must
/// return finish_shell immediately.
pub(super) fn run_startup_files(executor: &mut Executor, rc_override: Option<&str>) -> Option<i32> {
    // rubash#2129: a respawned internal child (process substitution,
    // coproc, async wrapper — every engine spawn site that re-execs
    // this shell stamps `__RUBASH_SHELL_PID` or `__RUBASH_COPROC_CHILD`,
    // which Executor::new folds into RESPAWNED_CHILD) is GNU's forked
    // subshell (execute_cmd.c:1576 execute_in_subshell): it inherits
    // the parent's POST-startup state through the respawn transport
    // and never runs the startup chain — not the profile/rc branches
    // and not $BASH_ENV. The #2072 fix gated the interactive defaults
    // and the history faces on this same door; the startup files were
    // the ungated face.
    if rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    // Run once per process: the four *_with_init drivers are
    // alternatives, but a driver re-entry must not re-source. The
    // guard is the process-local STARTUP_FILES_DONE static
    // (rubash#2133), not an env carrier — as a carrier it was exported
    // to children and suppressed a genuine nested shell's own startup
    // chain (see run_main's consume-on-read strip).
    if STARTUP_FILES_DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    // rubash#2129: the branch shape is this process's OWN invocation
    // shape (shell.c:540-549, shell.c:497-503), never the inherited
    // env carriers — see the OWN_* statics. A `-c` child of an
    // interactive session therefore takes the plain non-interactive
    // branch (no profile, no rc; $BASH_ENV only), exactly like GNU.
    let login = own_login_shell();
    let interactive = own_interactive_shell();
    // GNU shell.c:660-663 (in main, before run_startup_files): a
    // non-interactive shell unbinds the environment-imported PS1/PS2.
    // variables.c imports them like every other environment name;
    // only the interactive shape keeps them (and otherwise gets the
    // set_if_not defaults at the reader). rubash imported them and
    // never unbound, so `rubash -c 'echo $PS1'` echoed the
    // environment's prompt string where GNU prints nothing, and a
    // $BASH_ENV file's `[ -z "$PS1" ]` interactivity guard misread
    // (rubash#2536). The unbind sits after the respawn return above:
    // a fork keeps the parent's post-unbind binding state, it does
    // not re-derive it.
    if !interactive {
        executor.remove_env("PS1");
        executor.remove_env("PS2");
    }
    if !login {
        // The exit door reads the same carrier (the logout-file face
        // in finish_shell): a login mark this process did not earn
        // from its own argv[0]/argv must not make it run
        // ~/.bash_logout either — and dropping the carrier here also
        // stops it riding into this process's children. A genuine
        // login shell (own mark) keeps the carrier untouched.
        executor.remove_env("__RUBASH_LOGIN_SHELL");
    }
    // GNU shell.c run_startup_files branches on the invocation mode
    // (act_like_sh at shell.c:1216/1238, posixly_correct at
    // shell.c:1216/1223): read this process's own mode facts once —
    // act_like_sh from the OWN_* statics, posix from the option state
    // the invocation layer armed (POSIXLY_CORRECT import at
    // Executor::new, --posix in option parsing, the sh binding in
    // apply_invocation_shell_mode).
    let act_like_sh = own_act_like_sh();
    let posix = executor.shell_option_enabled("posix");
    // The $BASH_ENV directory diagnosis belongs to the same gated
    // branch that sources it: a sh/posix shell never touches
    // $BASH_ENV, so it never diagnoses it either.
    if !act_like_sh && !posix {
        diagnose_bash_env_directory(executor, interactive);
    }
    let no_profile = executor.get_env("__RUBASH_NO_PROFILE") == Some("1");
    let no_rc = executor.get_env("__RUBASH_NO_RC") == Some("1");
    let home = executor.get_env("HOME").unwrap_or_default();
    // The profile/rc branches need HOME; the $BASH_ENV branch below does
    // not (GNU sources it with HOME unset), so an empty HOME only empties
    // the file list instead of returning early (rubash#1479).
    let files = if home.is_empty() {
        Vec::new()
    } else {
        let exists = |path: &str| std::fs::metadata(executor.resolve_shell_path(path)).is_ok();
        // GNU shell.c gates BOTH login profile blocks on
        // posixly_correct == 0: the argv[0]-dash/--login block at
        // shell.c:1196 and the interactive non-posix arm at
        // shell.c:1223 (the posix arm, shell.c:1242-1245, sources
        // $ENV only). A posix-mode login shell therefore never runs
        // the profile chain — interactive it reads $ENV (the env-file
        // step below), non-interactive it reads nothing (rubash#2411).
        if login && !posix {
            login_profile_branch(home, no_profile, exists)
        } else if interactive && !no_rc && !act_like_sh && !posix {
            // GNU shell.c:1235-1239 / 1242-1245: the bashrc chain is
            // the plain-bash interactive arm only — an interactive
            // shell invoked as `sh` or in posix mode sources $ENV
            // (the env-file step below) instead of any rc file.
            rubash::invocation::nonlogin_interactive_files(home, rc_override, exists)
        } else {
            Vec::new()
        }
    };
    // issue312 gate: record the rc override sourced here (verbatim CLI
    // form, matching nonlogin_interactive_files) so the drivers'
    // direct run_init_file call can skip it — else interactive shells
    // source --rcfile twice. Only set when actually included: the
    // empty-HOME early return above and the non-interactive/login
    // shapes leave it unset and keep the direct call.
    if let Some(rc) = rc_override {
        if files.iter().any(|file| file == rc) {
            executor.set_env("__RUBASH_SOURCED_RC", rc);
        }
    }
    for file in files {
        let status = run_init_file(executor, &file);
        if executor.take_exit_jump_pending() {
            return Some(status);
        }
    }
    // GNU shell.c run_startup_files (shell.c:1214-1245): the env-file
    // step is selected by invocation mode (see
    // invocation::startup_env_file) — a non-interactive shell sources
    // $BASH_ENV only when it is neither posix mode nor invoked as
    // `sh` (rubash#2392; login shells included, after the profile
    // chain, rubash#1479), and an interactive sh/posix shell sources
    // $ENV in place of the rc chain suppressed above (rubash#2394).
    if let Some(file) =
        rubash::invocation::startup_env_file(executor, interactive, act_like_sh, posix)
    {
        let status = run_init_file(executor, &file);
        if executor.take_exit_jump_pending() {
            return Some(status);
        }
    }
    None
}

/// The login branch of run_startup_files (shell.c:1836-1880
/// run_login_profile_files): /etc/profile then the FIRST EXISTING of
/// ~/.bash_profile, ~/.bash_login, ~/.profile, honouring --noprofile. On
/// Windows the branch is deliberately empty — there is no real login
/// concept, so -l/--login is accepted and the pre-existing behavior is
/// kept (no sourcing, no regression; rubash#1158 changes only the
/// non-login interactive rc branch).
#[cfg(not(windows))]
fn login_profile_branch(
    home: &str,
    no_profile: bool,
    exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    if no_profile {
        Vec::new()
    } else {
        rubash::invocation::login_profile_files(home, exists)
    }
}

#[cfg(windows)]
fn login_profile_branch(
    _home: &str,
    _no_profile: bool,
    _exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    Vec::new()
}

/// GNU shell.c run_startup_files / maybe_execute_env_file: a
/// non-interactive shell sources $BASH_ENV; when that name is a
/// directory the read fails and bash reports `<file>: is a directory`
/// on stderr, then continues (execution is unaffected). The standalone
/// rubash binary silently ignored the failure (rubash#1146). Report
/// the directory case here, once per process (guarded by the caller's
/// run-once startup guard).
fn diagnose_bash_env_directory(executor: &mut Executor, interactive: bool) {
    // rubash#2129: `interactive` is the caller's OWN invocation shape,
    // not the inherited env carrier (see run_startup_files).
    if interactive {
        return;
    }
    let Some(bash_env) = executor
        .get_env("BASH_ENV")
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let path = executor.resolve_shell_path(bash_env);
    if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
        // GNU shell.c maybe_execute_env_file reports startup-file
        // failures with the shell's $0 and the lowercase strerror text
        // (`<script>: /tmp: is a directory`, rubash#1246) — the capital
        // "Is a directory" belongs to the script-ARGUMENT open path,
        // which is a different diagnostic and keeps it.
        let shell_name = executor
            .get_env("__RUBASH_SCRIPT_NAME")
            .filter(|value| !value.is_empty())
            .unwrap_or("rubash");
        eprintln!("{shell_name}: {bash_env}: is a directory");
    }
}

pub(super) fn run_stdin_script(executor: &mut Executor) -> i32 {
    // rubash#586: the driver lives in the library (script_driver) so every
    // entry — this binary's `-s`/`bash < file` route and the embedding
    // hosts' ShellInvocation -s route — runs the SAME on-demand reader
    // instead of a host-local slurp that pre-buffers the stream.
    rubash::script_driver::run_stdin_script(executor)
}

/// rubash#4296: run one deferred procsub body handed off by an
/// exiting parent shell (`--internal-procsub-body <carrier>
/// <body-file>`, dispatched in run_main). The parent wired this
/// process's fd 0 to the carrier file, so the body reads its
/// accumulated input from the real stdin exactly as a `-c` string
/// does, and its stdout/stderr are the inherited real stdio. The
/// body is GNU's forked reader, not a new session: the session-shape
/// carriers an interactive parent exports are scrubbed so the run
/// takes the plain command-string shape regardless of the
/// handing-off shell's session. Both scratch files belong to this
/// process — the parent deliberately never waits, so a body that
/// never finishes leaves them behind rather than blocking an exit.
pub(in super::super) fn run_internal_procsub_body(args: &[String]) -> i32 {
    let (Some(carrier), Some(body_file)) = (args.get(2), args.get(3)) else {
        return 2;
    };
    let source = fs::read_to_string(body_file).unwrap_or_default();
    let mut executor = Executor::new_process_exit();
    executor.set_env("__RUBASH_INTERACTIVE", "0");
    executor.set_env("__RUBASH_LOGIN_SHELL", "0");
    // The command-string machinery arms exec replacement for the
    // string's final unit when this process owns its image: the
    // body's last command would replace this process, and the
    // scratch cleanup below — and the body's own finish pass (its
    // EXIT trap, its own substitutions' sweep) — would never run.
    // A trailing `:` builtin takes the final slot instead, so the
    // body's last command runs as an ordinary command, exactly as
    // in the synchronous in-process delivery; a body `exit` still
    // ends this process itself. The string's exit status becomes
    // the no-op's, which no one observes — the parent never waits.
    let source = format!("{source}\n:");
    let code = run_command_string_with_init(&mut executor, &source, None);
    let _ = fs::remove_file(carrier);
    let _ = fs::remove_file(body_file);
    code
}

pub(in super::super) fn run_internal_pipeline_utility(name: &str, args: &[String]) -> ! {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut stdout = stdout.lock();
    match name {
        "yes" => {
            let line = if args.is_empty() {
                "y".to_string()
            } else {
                args.join(" ")
            };
            let chunk = format!("{line}\n").repeat(256);
            loop {
                if stdout.write_all(chunk.as_bytes()).is_err() || stdout.flush().is_err() {
                    std::process::exit(0);
                }
            }
        }
        "head" => {
            let count = internal_head_line_count(args).unwrap_or(10);
            let mut input = std::io::BufReader::new(stdin.lock());
            let mut line = Vec::new();
            for _ in 0..count {
                line.clear();
                match input.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if stdout.write_all(&line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = stdout.flush();
            std::process::exit(0);
        }
        "wc" => {
            let mut input = stdin.lock();
            let mut buffer = [0_u8; 8192];
            let mut lines = 0usize;
            loop {
                match input.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(size) => {
                        lines += buffer[..size].iter().filter(|byte| **byte == b'\n').count()
                    }
                    Err(_) => break,
                }
            }
            let _ = writeln!(stdout, "{lines}");
            std::process::exit(0);
        }
        _ => std::process::exit(127),
    }
}

fn internal_head_line_count(args: &[String]) -> Option<usize> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "-n" {
            return args.get(index + 1)?.parse().ok();
        }
        if let Some(value) = arg.strip_prefix("-n") {
            if !value.is_empty() {
                return value.parse().ok();
            }
        }
        if let Some(value) = arg.strip_prefix('-') {
            if !value.is_empty() && value.chars().all(|ch| ch.is_ascii_digit()) {
                return value.parse().ok();
            }
        }
        if let Some(value) = arg.strip_prefix("--lines=") {
            return value.parse().ok();
        }
        index += 1;
    }
    None
}
