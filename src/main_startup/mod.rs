mod startup_files;
use startup_files::*;
pub(super) use startup_files::{run_internal_pipeline_utility, run_internal_procsub_body};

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

#[derive(Default)]
pub(super) struct InputOptions {
    pub(super) expand_aliases: Option<bool>,
    imported_editor: Option<[bool; 2]>,
}

impl InputOptions {
    const EDITORS: [&'static str; 2] = ["emacs", "vi"];

    pub(super) fn save_editor(&mut self, executor: &Executor) {
        self.imported_editor
            .get_or_insert_with(|| Self::EDITORS.map(|name| executor.shell_option_enabled(name)));
    }

    pub(super) fn apply(self, executor: &mut Executor) {
        if executor.get_env("__RUBASH_INTERACTIVE") == Some("1") {
            executor.set_shopt_option("expand_aliases", self.expand_aliases.unwrap_or(true));
        } else if let Some(imported) = self.imported_editor {
            // GNU shell.c:1845 init_noninteractive disables editing AFTER
            // the CLI listings, BEFORE shell_initialize imports SHELLOPTS.
            // Rubash imports first, so undo only the command-line choices.
            for (name, enabled) in Self::EDITORS.into_iter().zip(imported) {
                if executor.shell_option_enabled(name) != enabled {
                    executor.set_shell_option(name, enabled);
                }
            }
        }
    }
}

pub(super) fn run_no_script_with_init(
    executor: &mut Executor,
    init_file: Option<&str>,
    input_options: InputOptions,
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
    input_options.apply(executor);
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
    input_options: InputOptions,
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
    input_options.apply(executor);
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
