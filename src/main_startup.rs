use super::*;

pub(super) fn run_command_string_with_init(
    executor: &mut Executor,
    command: &str,
    init_file: Option<&str>,
) -> i32 {
    // rubash#948: -c operand entry escaping — the boundary documented on
    // substitution_metadata::command_string_entry_text. The respawn
    // exclusion is a DOUBLE-ESCAPE exclusion only, not an all-`-c`
    // exclusion: a respawned `&`/coproc child's operand is serialized AST
    // already in transport spelling (E400 pairs, raw-byte markers) and must
    // not be re-escaped, while a user-supplied -c string is fresh source —
    // the same class as a script file or stdin — and gets marker-zone
    // entry escaping so a literal marker-zone char stays user data instead
    // of live protocol. The escaping preserves existing E400 pairs so
    // transport-spelled argv from a rubash parent is not double-encoded.
    let command = if rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        std::borrow::Cow::Borrowed(command)
    } else {
        std::borrow::Cow::Owned(rubash::script_driver::command_string_entry_text(command))
    };
    executor.inherit_process_stdin();
    // GNU shell.c:1969 initialize_job_control runs inside
    // initialize_shell_basics, long before the -c string is parsed, so the
    // `-m`-without-a-terminal diagnostics and `$-` drop land before any
    // command output (empirical: `bash -m -c 'echo $-'` -> two stderr lines
    // then `hBc`).
    apply_startup_job_control(executor);
    // rubash#2072: a respawned internal child is GNU's forked subshell
    // (execute_cmd.c:1576 execute_in_subshell), not a new interactive
    // process — shell.c init_interactive runs only for a process the
    // user invoked with -i, and this child's argv carries no -i (the
    // __RUBASH_INTERACTIVE marker merely rode the spawn env from the
    // interactive parent). Re-running the interactive defaults here
    // clobbered the verbatim-inherited option state (a parent's
    // `set +H` came back on inside every background child).
    // rubash#2129: the same reasoning covers a NON-respawned `-c`
    // child that inherited the marker — init_interactive is an
    // own-invocation step (shell.c:540-549), so the gate reads the
    // process's own shape, not the env carrier.
    if own_interactive_shell()
        && !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed)
    {
        apply_init_interactive_defaults(executor);
    }
    // shell.c:722 run_startup_files runs before the rcfile/-c string
    // (rubash#487): `bash -lc` reads the profile chain, `bash -ic` the rc
    // chain; `exit` in a startup file terminates before the command runs.
    // shell.c:764: start_debugger precedes run_one_command, so the starter
    // file lands before both the rc chain and the -c string.
    if executor.get_env("__RUBASH_DEBUGGER_MODE") == Some("1") {
        start_debugger(executor);
    }
    let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, interactive);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // rubash#297: `exit` in the rcfile terminates the shell before the
        // -c string runs (GNU builtins/exit.def -> exit_shell; verified
        // `bash --rcfile rc -i -c 'echo XC'` with `exit 7` in rc -> `A`
        // only, rc 7 — the -c string is never executed).
        if executor.take_exit_jump_pending() {
            let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
            return finish_shell(executor, status, interactive);
        }
    }
    // shell.c:546-547 `-i` forces init_interactive (histexp_flag -> H in
    // `$-`), and shell.c:799-811 runs bash_initialize_history + load_history
    // for every interactive shell — including one executing a -c string —
    // after the startup files. rubash#151: this path previously skipped
    // prepare_interactive_history entirely.
    // rubash#2072: same fork-child exclusion as the defaults above — a
    // respawned child neither loads $HISTFILE nor saves to it at exit;
    // GNU runs the history-file protocol only in the top-level
    // interactive shell (bashhist.c load_history / exit_shell's
    // maybe_save_shell_history on the reader shell).
    // rubash#2129: gated on the OWN invocation shape for the same
    // reason as the defaults above — an inherited marker alone does
    // not make this `-c` process interactive.
    if own_interactive_shell()
        && !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed)
    {
        prepare_interactive_history(executor);
    }
    let line_offset = executor
        .get_env("__RUBASH_LINE_OFFSET")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
    // bash -c text goes through the same grouped driver when it enables
    // aliases or history: `bash -c 'alias a=b\na'` must see the definition
    // before the reader expands `a` (GNU reads command-by-command,
    // parse.y:3249), and `bash -c 'set -H\necho !!'` must expand history on
    // the lines read after `set -H` runs (bashhist.c pre_process_line is
    // applied per input line as the parser pulls it).
    // Either way this is shell.c run_one_command, NOT reader_loop:
    // current_command_number never increments (`\#` prints 1 — GNU probe
    // target/gapfix2/cc.sh).
    executor.set_command_string_mode(true);
    // rubash#1497: arm the final-unit exec replacement for this -c
    // string (consumed by its last reader unit; the grouped driver
    // re-arms per group so only the final group carries it).
    // Respawned children (background/coproc bodies) run under a
    // different process contract — the parent shell reaps and reports
    // them as jobs — so they never arm.
    if !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        executor.set_command_string_final_pending(true);
    }
    // rubash#414: alias expansion live at reader start (CLI -o posix /
    // --posix / -O expand_aliases — shell.c:1853 init_noninteractive sets
    // expand_aliases = posixly_correct) takes the incremental grouped
    // driver; GNU's reader is always command-by-command.
    let alias_live_at_start = executor.alias_expansion_enabled();
    // rubash#2332: a respawned child's `-c` text IS its transported
    // root body; arm the root-span re-seed for exactly this driver
    // call (run_source_impl consumes the __RUBASH_FORK_ROOT_SPANS
    // install unit by unit while armed). Ordinary `-c` strings carry
    // no install and the re-seed is a no-op for them.
    executor.set_root_line_span_run_armed(true);
    // shell.c run_one_command executes the -c string through
    // parse_and_execute (builtins/evalstring.c), whose DISCARD arm
    // folds the pre-set status to EXECUTION_FAILURE and continues the
    // string (evalstring.c:425-442) — unlike the script reader_loop
    // (eval.c:111-118), which preserves the pre-set status. Enter the
    // frame for the run so the discard catches fold the same way
    // (rubash#2369: `bash -c 'echo ${BASH_SOURCE:=X}'` exits 1).
    let saved_frame = executor.enter_parse_and_execute_frame();
    let status = if script_uses_history(&command)
        || script_uses_aliases(&command, alias_live_at_start)
        || rubash::script_driver::script_may_toggle_verbose(&command)
    {
        run_script_with_history(executor, &command, None)
    } else {
        // rubash#2773: GNU reads a `-c` string line by line like any
        // other input (flags.c:284 echo_input_at_read = verbose_flag;
        // parse.y:2712 prints each line as read, under the flag state
        // then in effect — verified against GNU bash 5.3.20: a
        // mid-string `set +v` stops the echo, a mid-string `set -v`
        // starts it). The scan above routed every string that may
        // toggle the flag to the grouped reader, whose per-line read
        // point samples the live state; on this fast path the entry
        // state is the state at every line's read, so one boundary
        // echo of the whole string is the same answer.
        rubash::script_driver::echo_verbose_input_lines(executor, &command);
        run_source_with_line_offset(executor, &command, interactive, line_offset, None, None)
    };
    executor.exit_parse_and_execute_frame(saved_frame);
    executor.set_root_line_span_run_armed(false);
    // rubash#2928: a `-c` string has no second read after its last
    // list, so GNU never prints its background death notices (parse.y
    // shell_getc has no next pull) — drop them before finish_shell's
    // stream-end flush. Foreground notices stay (GNU reports those
    // synchronously from wait_for). Respawned children keep the
    // stream-end behavior: their own background deaths belong to the
    // transporting parent's job table, not this `-c` run.
    if !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        executor.drop_pending_background_signal_notices();
    }
    executor.set_command_string_mode(false);
    finish_shell(executor, status, interactive)
}

pub(super) fn run_script_file_with_init(
    executor: &mut Executor,
    script: &str,
    args: &[String],
    init_file: Option<&str>,
) -> i32 {
    // GNU shell.c:1969 initialize_job_control runs before open_shell_script
    // (shell.c:1572), so the `-m`-without-a-terminal diagnostics precede
    // both the script-name binding and any script output, and report the
    // shell's own name, not the script's (empirical: `bash -m p.sh` ->
    // "bash: cannot set terminal process group ... / no job control in this
    // shell" then `hB`).
    apply_startup_job_control(executor);
    // GNU shell.c:1572-1601 (open_shell_script): the script name is tried
    // as given; when that fails and the name has no path separator, it is
    // searched in $PATH (find_path_file, findcmd.c:258) - that is how
    // "bash ls" finds and then refuses the binary /bin/ls.
    let mut path = executor.resolve_shell_path(script);
    let mut bytes = fs::read(&path).ok();
    // rubash#2302: when the PATH search below supplies the file, GNU
    // open_shell_script REPLACES filename with the found path
    // (shell.c:1595-1597: filename = path_filename) and push_source
    // records THAT name in BASH_SOURCE (shell.c:1640 push_source
    // (filename)) — while dollar_vars[0] keeps script_name as spelled
    // (shell.c:1613). Remember the found name for the reader seed.
    let mut path_found_name: Option<String> = None;
    if bytes.is_none() && !script.contains('/') && !script.contains('\\') {
        if let Some(found) = executor.find_script_on_path(script) {
            if let Ok(found_bytes) = fs::read(&found) {
                // rubash#2317: the recorded name is the search's own
                // string — the as-written join of the winning PATH
                // element (find_in_path_element's sh_makepath) — so a
                // relative element records `sub/name`, not the anchored
                // absolute form `found` carries for the open. Fall back
                // to the found path's display form if the walk no
                // longer resolves the name.
                let recorded = executor
                    .find_script_recorded_name(script)
                    .unwrap_or_else(|| found.to_string_lossy().into_owned());
                path_found_name = Some(executor.script_identity_display_path(&recorded));
                path = found;
                bytes = Some(found_bytes);
            }
        }
    }
    let Some(bytes) = bytes else {
        // GNU shell.c:1572-1601 open_shell_script: on open failure,
        // file_error(filename) prints the diagnostic and
        // sh_exit ((e == ENOENT) ? EX_NOTFOUND : EX_NOINPUT) exits 127
        // for a missing file and 126 for every other open error
        // (shell.h:65-66 EX_NOINPUT=126, EX_NOTFOUND=127); the directory
        // case (file_isdir, just below the open) prints "Is a directory"
        // with the same EX_NOINPUT. Windows reports ERROR_ACCESS_DENIED
        // when a directory is opened, so classify from metadata rather
        // than the errno of the failed read (rubash#262).
        let is_dir = std::fs::metadata(&path)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        let (message, code) = match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => ("Is a directory".to_string(), 126),
            Ok(_) => ("Permission denied".to_string(), 126),
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::NotFound {
                    127
                } else {
                    126
                };
                (rubash::posix_errors::message(&e), code)
            }
        };
        // GNU error.c:90-117 get_name_for_error: in non-interactive mode,
        // $0 (dollar_vars[0]) is used as the error prefix. When running
        // `${THIS_SH} ./errors1.sub`, $0 is the full path of the shell
        // executable (e.g. /usr/local/bin/bash). The directory arm is the
        // exception: open(2) succeeds on a directory, so dollar_vars[0]
        // has already been rebound to the spelled script name when
        // file_isdir reports EISDIR (shell.c:1604-1620) — `bash /`
        // reports `/: /: Is a directory`, not `bash: /: Is a directory`.
        // Every other failure happens at open, before the rebind, so the
        // prolog stays the shell's own name.
        if is_dir {
            // The filename slot is the name GNU opened: the spelled
            // operand, or the PATH-found path when the search supplied
            // it (shell.c:1595-1597 replaces filename with
            // path_filename).
            let shown = path_found_name.as_deref().unwrap_or(script);
            eprintln!("{script}: {shown}: {message}");
        } else {
            let shell_name = executor
                .get_env("__RUBASH_SHELL_NAME")
                .or_else(|| executor.get_env("BASH_ARGV0"))
                .unwrap_or("bash");
            eprintln!("{shell_name}: {script}: {message}");
        }
        return code;
    };
    // GNU shell.c:1685-1692 + general.c:718-741 (check_binary_file): a
    // script whose first line (two lines when it starts with a #!
    // interpreter specifier) contains NUL, or an ELF image, is refused with
    // "cannot execute binary file" and EX_BINARY_FILE (126).
    if check_binary_file(&bytes) {
        // GNU shell.c:1685-1692 + error.c:74-117: dollar_vars[0] was
        // rebound to the spelled script name right after the open
        // (shell.c:1604-1609), so internal_error's prolog is the script
        // name and the %s is the opened filename — `bash /bin/sh`
        // reports `/bin/sh: /bin/sh: cannot execute binary file`,
        // `bash ls` (PATH hit) reports `ls: /bin/ls: ...`. The
        // invocation suite's `sed 's|^.*: ||'` normalizes the full
        // form back to the bare diagnostic, so emitting the GNU prolog
        // is correct under both harnesses.
        let shown = path_found_name.as_deref().unwrap_or(script);
        eprintln!("{script}: {shown}: cannot execute binary file");
        return 126;
    }
    // general.c:718 check_binary_file is GNU's ONLY script rejection gate
    // (ELF magic / NUL in the first line, two with `#!`); shell.c reads the
    // rest as raw bytes with no UTF-8 validity check, so invalid-sequence
    // bytes decode as raw-byte marker pairs instead of refusing the script
    // (rubash#132).
    let contents = rubash::script_driver::bytes_to_script_text(&bytes);

    // GNU shell.c:1572-1601 binds dollar_vars[0] to the script name exactly
    // as the caller spelled it. rubash's native launch cannot see that
    // spelling: an MSYS-style caller passes `/d/...` and the MSYS runtime
    // hands native processes a converted `D:/...` argv. The shell's own $PWD
    // displays in the POSIX domain (shell_pwd_display_path), so $0 and
    // BASH_SOURCE must be mapped back to that same domain or
    // dirname/parameter-chops compose across two path domains
    // (rubash#224: bats-core builds `1-D:\...src` when BASH_SOURCE is `D:/`
    // while $PWD stays `/d/`). Relative and already-POSIX names pass through
    // unchanged.
    let script_name = if script.as_bytes().get(1) == Some(&b':') {
        executor.script_identity_display_path(script)
    } else {
        script.to_string()
    };
    // rubash#2302: __RUBASH_SCRIPT_NAME is the reader-name carrier (it
    // seeds BASH_SOURCE and the in-script diagnostic names), so it
    // takes the PATH-found name when the search supplied the file;
    // BASH_ARGV0 ($0) keeps the spelled name either way (shell.c:1613
    // vs shell.c:1640, above).
    let reader_name = path_found_name.as_deref().unwrap_or(&script_name);
    executor.set_env("__RUBASH_SCRIPT_NAME", reader_name);
    // rubash#3105: the script name is raw argv seeding a
    // shell-visible variable — entry-encode it (GNU binds
    // dollar_vars[0] verbatim, shell.c:1613-1614). The reader-name
    // carrier above keeps the raw spelling.
    executor.set_env("BASH_ARGV0", &entry_encode_argv_value(&script_name));
    // shell.c:1613 rebinds dollar_vars[0] to script_name at every script
    // entry, so a parent's BASH_ARGV0 assignment snapshot must not survive
    // the boundary (the __RUBASH_* keys ride the process env).
    executor.remove_env("__RUBASH_ARGV0_AFTER_UNSET");
    executor.inherit_process_stdin();
    // rubash#3105: script-file positionals are raw argv words.
    executor.set_positional_params(entry_encode_argv(args));
    // rubash#3909: bind_args latch (shell.c:1504-1529) — see the `-c`
    // arm above.
    executor.latch_bash_argv_after_startup_bind();
    // shell.c:722 run_startup_files precedes the rcfile/script body
    // (rubash#487): `bash -l script` reads the profile chain first.
    // shell.c:795: start_debugger gates scripts too, before any body
    // command runs.
    if executor.get_env("__RUBASH_DEBUGGER_MODE") == Some("1") {
        start_debugger(executor);
    }
    // shell.c:546-547: forced_interactive (`-i script`) reaches
    // init_interactive too, and shell.c:580 shell_initialize then applies
    // the history-variable defaults (variables.c:654-661) — both BEFORE
    // the startup files (shell.c:722). Without this arm the engine never
    // defaults the history option or HISTFILE on the script-file path,
    // and after the niubash#661 removal of the post-startup re-default
    // the session would neither load nor save at all.
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        apply_interactive_history_defaults(executor);
    }
    let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, interactive);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // rubash#297: `exit` in the rcfile terminates the shell before the
        // script body runs (GNU builtins/exit.def -> exit_shell).
        if executor.take_exit_jump_pending() {
            let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
            return finish_shell(executor, status, interactive);
        }
    }
    // shell.c:546-547 + 799-811: `-i` before a script file still forces
    // init_interactive and the interactive history setup, so `$-` gains
    // H (rubash#151: previously missing on this path; empirical GNU:
    // `bash -i p.sh` -> `himBH`).
    let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
    if interactive {
        prepare_interactive_history(executor);
    }
    // shell.c:1715-1717: `bash -i scriptname` with a non-tty script fd runs
    // init_interactive_script, which zeroes GNU's `interactive` C global
    // (keeping interactive_shell=1) — so an `exit` inside the script does
    // not echo "exit" the way a reader-phase exit does. Only the
    // exit.def:59-62 echo is suppressed (rubash#297).
    executor.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
    let uses_hist = script_uses_history(&contents);
    // rubash#414: alias expansion live at reader start (CLI -o posix /
    // --posix / -O expand_aliases — shell.c:1853) takes the incremental
    // grouped driver, matching GNU's command-by-command reader.
    let uses_alias = script_uses_aliases(&contents, executor.alias_expansion_enabled());
    // rubash#1093: a runtime `shopt -s extglob` (eval/function/sourced
    // file) opens the parse-time extglob gate for later commands under
    // GNU's incremental script reader, but the whole-file fast path
    // below already parsed them. Route such scripts through the grouped
    // driver, which lexes each group after the previous groups ran.
    let uses_parse_gates = script_uses_runtime_parse_gates(&contents);
    // rubash#2960: a script that may leave `onecmd` standing — or one
    // entered with the flag already on (`-t` at invocation, read
    // through the option's env key like apply_startup_job_control
    // reads monitor's) — needs the grouped reader's per-unit
    // consultation (eval.c:206-207); the whole-file fast path has no
    // unit boundary to consult at.
    let uses_onecmd =
        script_may_set_onecmd(&contents) || executor.get_env("__RUBASH_SETOPT_onecmd") == Some("1");
    // rubash#2773: `set -v` echo is a READ-time effect (flags.c:284
    // echo_input_at_read = verbose_flag; parse.y:2712 prints the line
    // as read, under the flag state then in effect). A script that
    // may toggle verbose mid-read — or one entered with the flag
    // already on — needs the grouped reader's per-line read point;
    // the whole-file fast path parses every line before any of them
    // executes, so it can neither start echoing at a mid-script
    // `set -v` nor stop at a `set +v`.
    let uses_verbose = rubash::script_driver::script_may_toggle_verbose(&contents)
        || executor.shell_option_enabled("verbose");
    let status = if uses_hist || uses_alias || uses_parse_gates || uses_onecmd || uses_verbose {
        run_script_with_history(executor, &contents, None)
    } else {
        run_source(executor, &contents, interactive)
    };
    executor.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");

    finish_shell(executor, status, interactive)
}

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
fn apply_init_interactive_defaults(executor: &mut Executor) {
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
fn apply_interactive_history_defaults(executor: &mut Executor) {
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

pub(super) fn apply_interactive_alias_default(executor: &mut Executor, explicit: Option<bool>) {
    if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
        executor.set_shopt_option("expand_aliases", explicit.unwrap_or(true));
    }
}

pub(super) fn run_no_script_with_init(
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

pub(super) fn run_stdin_script_with_init(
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
fn init_file_needs_direct_run(executor: &Executor, init_file: &str) -> bool {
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
fn start_debugger(executor: &mut Executor) {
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
        }
    }
}

fn run_init_file(executor: &mut Executor, init_file: &str) -> i32 {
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
fn run_startup_files(executor: &mut Executor, rc_override: Option<&str>) -> Option<i32> {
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

fn run_stdin_script(executor: &mut Executor) -> i32 {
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
pub(super) fn run_internal_procsub_body(args: &[String]) -> i32 {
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

pub(super) fn run_internal_pipeline_utility(name: &str, args: &[String]) -> ! {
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
