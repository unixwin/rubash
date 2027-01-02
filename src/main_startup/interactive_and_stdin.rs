use super::*;

/// shell.c:1830-1842 init_interactive: `-i` forces the interactive
/// defaults IMMEDIATELY (shell.c:540-549), long before the startup files
/// run — expand_aliases, history on, and histexp_flag (the H in `$-`).
/// init_interactive never sets no_line_editing, so the readline DEFAULT
/// editing mode applies: `[[ -o emacs ]]` is
/// `no_line_editing == 0 && rl_editing_mode == 1`
/// (builtins/set.def:446-449) and readline defaults to emacs — ON for
/// every interactive shell regardless of stdin being a tty (rubash#312:
/// `--rcfile`/`-s`/`-c` paths under piped stdin kept it off and killed
/// ble.sh at its noediting gate). shell.c:1863-1870
/// init_interactive_script (the `bash -i script` path) instead runs
/// init_noninteractive first — `no_line_editing = 1` — which is why that
/// one shape reports emacs OFF; the script-file init path therefore does
/// NOT call this. `--noediting` (no_line_editing=1) and an explicit
/// `-o vi` both keep emacs off.
pub(super) fn apply_init_interactive_defaults(executor: &mut Executor) {
    // GNU shell.c:1835-1837 init_interactive: `if (enable_history_list ==
    // -1) enable_history_list = 1;` — the interactive default arms history
    // only when nothing has set the option yet; a preset (an embedding
    // host, a host contract carrier) stands. Forcing the option ON here is
    // what a startup file's `set +o history` must be able to survive: the
    // defaults run BEFORE the startup files, whose opt-out is the user's
    // word (niubash#660 — the unconditional set made an opted-out shell
    // record and save anyway).
    apply_interactive_history_defaults(executor);
    // GNU shell.c:1839 init_interactive seeds histexp_flag from the
    // invocation-time state (bashhist.c: the interactive default is
    // HISTEXPAND_DEFAULT) — an explicit `+H` on the command line has
    // already written the carrier by now and must survive the default
    // (rubash#2733). Same set-if-unset shape as the history default
    // in apply_interactive_history_defaults.
    if executor.get_env("__RUBASH_SETOPT_histexpand").is_none() {
        executor.set_shell_option("histexpand", true);
    }
    if executor.get_env("__RUBASH_NO_EDITING") == Some("1") {
        return;
    }
    if executor.get_env("__RUBASH_SETOPT_vi") == Some("1") {
        return;
    }
    executor.set_shell_option("emacs", true);
}

/// The interactive defaults of the history-WRITE family, applied at
/// startup-option time — before the startup files can override either.
///
/// GNU shell.c:1835-1837 init_interactive: `if (enable_history_list == -1)
/// enable_history_list = 1;` — the option default arms history only when
/// nothing has set it yet. GNU variables.c:654-661 initialize_shell_variables
/// (shell.c:580 shell_initialize, right after init_interactive at 547 and
/// still BEFORE run_startup_files at 722): `if (remember_on_history) {
/// name = bash_default_histfile(); set_if_not("HISTFILE", name); }` —
/// bashhist.c:420 bash_default_histfile is the user's ~/.bash_history.
/// Both are set_if_not-shaped: a preset or an inherited value stands, and
/// a startup file may freely reassign or unset HISTFILE afterwards — the
/// post-startup load site (shell.c:806-811) reads whatever HISTFILE then
/// holds and never re-defaults it (niubash#661: the engine re-defaulted
/// HISTFILE AFTER the startup files, resurrecting the default after an
/// rcfile `unset HISTFILE` so the shell loaded and saved the default file
/// anyway).
pub(super) fn apply_interactive_history_defaults(executor: &mut Executor) {
    if executor.get_env("__RUBASH_SETOPT_history").is_none() {
        executor.set_shell_option("history", true);
    }
    // The remember_on_history gate: the option default above just armed
    // the carrier when absent, so the carrier now reads "1"/"0".
    if executor.get_env("__RUBASH_SETOPT_history") != Some("1") {
        return;
    }
    if executor.get_env("HISTFILE").is_none() {
        if let Some(home) = executor.get_env("HOME") {
            if !home.is_empty() {
                executor.set_env("HISTFILE", &format!("{home}/.bash_history"));
            }
        }
    }
}

pub(in super::super) fn apply_interactive_alias_default(
    executor: &mut Executor,
    explicit: Option<bool>,
) {
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        executor.set_shopt_option("expand_aliases", explicit.unwrap_or(true));
    }
}

pub(in super::super) fn run_no_script_with_init(
    executor: &mut Executor,
    init_file: Option<&str>,
    alias_expansion_override: Option<bool>,
) -> i32 {
    // GNU shell.c:541-547: `forced_interactive (-i) || (no -c command and
    // no --wordexp and (no remaining operands or -s) and isatty(stdin) and
    // isatty(stderr))` -> init_interactive, which runs before the startup
    // files. Every caller of this driver has consumed its operands (bare
    // invocation or trailing options only), so the tty pair alone derives
    // the same interactivity `-i` forces. stderr not a terminal (e.g.
    // `rubash 2>log` on a console) keeps the shell NON-interactive — GNU
    // then reads the tty stdin as a plain script with no prompts.
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        // rubash#2129: the tty pair is this process's OWN interactive
        // shape (shell.c:540-549) — record it even when the env carrier
        // already rode in, so a genuine nested interactive shell still
        // sources its startup files.
        OWN_INTERACTIVE_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
        if executor.get_env("__RUBASH_INTERACTIVE").is_none() {
            executor.set_env("__RUBASH_INTERACTIVE", "1");
        }
    }
    apply_interactive_alias_default(executor, alias_expansion_override);
    executor.inherit_process_stdin();
    apply_startup_job_control(executor);
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        apply_init_interactive_defaults(executor);
    }
    // shell.c:722 run_startup_files before the rcfile/reader (rubash#487):
    // a bare login shell reads the profile chain, a non-login interactive
    // shell reads the rc chain.
    // shell.c:795: start_debugger fires here too, but only when this shell
    // is NOT interactive (`reading_shell_script || interactive_shell == 0`)
    // — a piped-stdin bare invocation is exactly GNU's plain-script case.
    if executor.get_env("__RUBASH_DEBUGGER_MODE") == Some("1")
        && executor.get_env("__RUBASH_INTERACTIVE") != Some("1")
    {
        start_debugger(executor);
    }
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, true);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // GNU: `exit` in a sourced startup file terminates the shell —
        // builtins/exit.def exit_builtin -> exit_shell unwinds through the
        // evalstring parse_and_execute driven by run_startup_files
        // (shell.c:722), and NOTHING after it runs: not the interactive
        // reader, not the remaining stdin (rubash#297; verified GNU 5.3.0:
        // `bash --rcfile rc -i < stdin` with `echo A\nexit 7\necho B` ->
        // stdout `A`, stderr empty, rc 7, stdin line never read).
        if executor.take_exit_jump_pending() {
            return finish_shell(executor, status, true);
        }
    }
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        // shell.c:806-811 runs after the startup files; the -i no-arg
        // fallback previously did this before them (main.rs call site).
        prepare_interactive_history(executor);
    }
    // parse.y:1710-1711: an interactive shell reads EVERY command through
    // yy_readline_get -> bashline.c:460-461 bash_readline -> readline(),
    // whose prompt stream is stderr — for the tty (console) case just as
    // for the piped one. The old branch here ran a placeholder banner +
    // hardcoded `$ ` reader instead (rubash#419).
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        run_interactive_stdin(executor)
    } else {
        run_stdin_script(executor)
    }
}

pub(in super::super) fn run_stdin_script_with_init(
    executor: &mut Executor,
    init_file: Option<&str>,
    alias_expansion_override: Option<bool>,
) -> i32 {
    // GNU shell.c:541-547: the interactive test's second arm is
    // `(arg_index == argc) || read_from_stdin`; `-s` sets read_from_stdin,
    // so tty stdin + tty stderr make `bash -s` interactive too. Without
    // `-i` and with a piped stdin the shell stays non-interactive.
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        // rubash#2129: the tty pair is this process's OWN interactive
        // shape (shell.c:540-549) — record it even when the env carrier
        // already rode in, so a genuine nested interactive shell still
        // sources its startup files.
        OWN_INTERACTIVE_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
        if executor.get_env("__RUBASH_INTERACTIVE").is_none() {
            executor.set_env("__RUBASH_INTERACTIVE", "1");
        }
    }
    apply_interactive_alias_default(executor, alias_expansion_override);
    executor.inherit_process_stdin();
    // Same ordering as the script-file path: shell.c:1969
    // initialize_job_control precedes stdin reader setup, and shell.c:547 +
    // 799-811 make `-i -s` an interactive shell with history initialized, so
    // `$-` gains H (rubash#151; empirical GNU: `echo 'echo $-' | bash -i -s`
    // -> `himBHs`).
    apply_startup_job_control(executor);
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        apply_init_interactive_defaults(executor);
    }
    // shell.c:722 run_startup_files before the rcfile/stdin reader
    // (rubash#487), same branch structure as the no-script driver.
    // shell.c:795's gate covers the stdin script reader as well.
    if executor.get_env("__RUBASH_DEBUGGER_MODE") == Some("1") {
        start_debugger(executor);
    }
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, true);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // rubash#297: `exit` in the rcfile terminates the shell before the
        // stdin reader starts (GNU builtins/exit.def -> exit_shell; verified
        // `bash --rcfile rc -i -s < stdin` -> `A`, rc 7, stdin unread).
        if executor.take_exit_jump_pending() {
            let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
            return finish_shell(executor, status, interactive);
        }
    }
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        prepare_interactive_history(executor);
    }
    // Interactive (-i forced, or the `-s` tty pair above): GNU reads the
    // commands through readline with the prompt on stderr (parse.y:1710
    // yy_readline_get; verified WSL GNU 5.3.0: `printf 'echo $-\n' | bash
    // -i -s` renders PS1 on stderr before the echo). Non-interactive `-s`
    // with piped stdin stays the promptless script driver.
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        run_interactive_stdin(executor)
    } else {
        run_stdin_script(executor)
    }
}
