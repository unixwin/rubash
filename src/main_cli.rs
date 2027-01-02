//! CLI option parsing, startup flags, and operand modes for `rubash`.

use super::*;

pub(super) fn apply_cli_shell_flags(executor: &mut Executor, option: &str) -> bool {
    let (enabled, flags) = if let Some(flags) = option.strip_prefix('-') {
        (true, flags)
    } else if let Some(flags) = option.strip_prefix('+') {
        (false, flags)
    } else {
        return false;
    };
    if flags.is_empty() || flags.contains('c') || flags.contains('o') || flags.contains('s') {
        return false;
    }
    // Validate every letter in the cluster before mutating any shell option
    // so an unrecognized flag like `-xO` cannot leave earlier flags applied.
    let Some(names) = flags
        .chars()
        .map(cli_shell_flag_name)
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    for name in names {
        executor.set_shell_option(name, enabled);
        // rubash#131: under -n nothing executes, so a top-level
        // `shopt -s extglob` line must not open the parse-time extglob
        // gate for later lines (GNU parses but never runs the shopt;
        // verified: `bash -n` on shopt+pattern still fails rc 2).
        if name == "noexec" {
            rubash::lexer::set_parse_execution_expected(!enabled);
        }
    }
    true
}

pub(super) fn cli_shell_flag_name(flag: char) -> Option<&'static str> {
    // The full letter set GNU's parse_shell_options (shell.c:913-974)
    // admits as invocation shell flags — the same table the library
    // keeps for its own invocation parse (invocation.rs cli_flag_name).
    // The partial table that stood here made every unlisted letter
    // fall through to the script-operand arm, so `rubash -t script`
    // treated `-t` as the script name and exited 127 (rubash#2960);
    // completing the table from the library's own list fixes the
    // class, not just the one letter.
    match flag {
        'a' => Some("allexport"),
        'b' => Some("notify"),
        'e' => Some("errexit"),
        'f' => Some("noglob"),
        'h' => Some("hashall"),
        'k' => Some("keyword"),
        'm' => Some("monitor"),
        'n' => Some("noexec"),
        'p' => Some("privileged"),
        'r' => Some("restricted"),
        't' => Some("onecmd"),
        'u' => Some("nounset"),
        'v' => Some("verbose"),
        'x' => Some("xtrace"),
        'B' => Some("braceexpand"),
        'C' => Some("noclobber"),
        'E' => Some("errtrace"),
        'H' => Some("histexpand"),
        'P' => Some("physical"),
        'T' => Some("functrace"),
        _ => None,
    }
}

/// GNU jobs.c:4735 initialize_job_control (shell.c:1969 passes force =
/// jobs_m_flag) ends with jobs.c:4869 `change_flag ('m', job_control ? '-' :
/// '+')`. Without a terminal to take a process group on, give_terminal_to /
/// tcgetpgrp fail with ENOTTY, job_control stays 0, and two
/// sys_error/internal_error lines are printed (jobs.c:4844 "cannot set
/// terminal process group (%d)" and jobs.c:4858 "no job control in this
/// shell") before `m` is dropped from `$-`. Windows has no POSIX terminal
/// process groups, so stderr-not-a-terminal is the honest port of that
/// branch for the non-interactive `-m` arm below: the option is turned back
/// off exactly as jobs.c:4869 does. The interactive arm runs the SAME
/// establishment through the engine funnel
/// (script_driver::establish_interactive_job_control, rubash#2948): the
/// WSL 5.3.0 probe behind the old unconditional set (`bash -i -c 'echo $-'`
/// -> `himBHc`) ran WITH a terminal — without one GNU drops `m` there too
/// (5.3.20: `hiBHc` + the two diagnostics).
pub(super) fn apply_startup_job_control(executor: &mut Executor) {
    // A respawned `rubash -c` background child (marked with
    // __RUBASH_SHELL_PID by the background-spawn path) is GNU's forked
    // child: it inherits the parent's job_control state and NEVER re-runs
    // initialize_job_control, so the terminal-grab diagnostics cannot fire
    // there (rubash#234: a monitored `sleep 0.1 &` printed the two-line
    // noise from the child's startup while GNU's exec'd sleep is silent).
    if rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
    if interactive {
        // jobs.c:4869 `change_flag ('m', job_control ? '-' : '+')`: for
        // interactive shells the letter is initialize_job_control's
        // RESULT, not the interactive bit — established when a
        // controlling terminal can be taken, dropped (with the two
        // diagnostics) when it cannot, with or without an explicit
        // -m/-o monitor (rubash#2948). The engine funnel owns the
        // rule so the library entries land on the same answer.
        rubash::script_driver::establish_interactive_job_control(executor);
        // jobs.c:4871 `if (interactive) get_tty_state ()` -> jobs.c:2647-2648
        // -> winsize.c:98-100: initialize_job_control binds LINES/COLUMNS
        // from the controlling terminal before the startup files run
        // (shell.c:1969 precedes run_startup_files at shell.c:722), so an
        // interactive rcfile sees real values (rubash#300; ecosweep GNU
        // baseline: `--rcfile t3.rc -i` echoes COLUMNS=80 from the console).
        rubash::script_driver::bind_interactive_console_winsize(executor);
        return;
    }
    // shell_option_enabled semantics via the option's env key (options.rs:323
    // shell_option_key); monitor defaults off (options.rs:66-69), so "1" is
    // an explicit enable (-m or -o monitor).
    if executor.get_env("__RUBASH_SETOPT_monitor") != Some("1") {
        return;
    }
    if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        // Non-interactive with a real terminal on stderr: GNU takes the
        // terminal process group successfully and keeps `m`.
        return;
    }
    executor.set_shell_option("monitor", false);
    let shell_name = executor
        .get_env("__RUBASH_SHELL_NAME")
        .or_else(|| executor.get_env("BASH_ARGV0"))
        .unwrap_or("bash");
    // jobs.c:4844 prints shell_pgrp (jobs.c:4737 getpgid (0)), not
    // the shell's pid (rubash#2774) — the shared helper owns the value.
    eprintln!(
        "{shell_name}: cannot set terminal process group ({}): Inappropriate ioctl for device",
        rubash::script_driver::shell_process_group_id()
    );
    eprintln!("{shell_name}: no job control in this shell");
}

/// State produced by the GNU long-option parser (shell.c:838-889).
#[derive(Default)]
pub(super) struct LongOptionState {
    pub(super) init_file: Option<String>,
    pub(super) pretty_print: bool,
    pub(super) dump_strings: bool,
    pub(super) dump_po: bool,
}

/// The long-option table of the contractual GNU 5.3.0 build
/// (shell.c:254-284 with DEBUGGER and TRANSLATABLE_STRINGS enabled and
/// WORDEXP_OPTION disabled - the same 16 entries the usage block lists).
// LONG_OPTIONS / LONG_OPTIONS_WITH_VALUE live in `rubash::usage` since the
// #585 host-half move: the usage tables print from the lib so every
// embedding binary answers identically.
use rubash::usage::{LONG_OPTIONS, LONG_OPTIONS_WITH_VALUE};

/// Read just the restriction decision before constructing the executor.
/// As in shell.c:838-975, -c leaves options open until the command word,
/// while -o, -O and value-taking long options consume the next word.
pub(super) fn requests_restriction(args: &[String]) -> bool {
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        if matches!(word, "-" | "--") || !word.starts_with(['-', '+']) {
            break;
        }
        let flags = &word[1..];
        if word.starts_with('-') {
            let name = flags.strip_prefix('-').unwrap_or(flags);
            if LONG_OPTIONS.contains(&name) || matches!(word, "--profile" | "--profile-output") {
                if name == "restricted" {
                    return true;
                }
                if LONG_OPTIONS_WITH_VALUE.contains(&name) || word == "--profile-output" {
                    words.next();
                }
                continue;
            }
        }
        for flag in flags.chars() {
            match flag {
                'r' if word.starts_with('-') => return true,
                'o' | 'O' => {
                    words.next();
                }
                _ if !rubash::usage::is_short_option_letter(flag) => return false,
                _ => {}
            }
        }
    }
    false
}

/// The set -o short-flag letters GNU's change_flag accepts
/// (shell.c:966-971 reports any other character as an invalid option) now
/// lives in `rubash::usage::SHORT_OPTIONS` / `is_short_option_letter`, the
/// same table the product help is generated from.
pub(super) fn parse_long_options(
    executor: &mut Executor,
    args: &[String],
    state: &mut LongOptionState,
    argv0: Option<&str>,
    startup_error_name: &str,
) -> (usize, Option<i32>) {
    let mut index = 0usize;
    while index < args.len() && args[index].starts_with('-') {
        let arg = args[index].as_str();
        let (long_form, name) = match arg.strip_prefix("--") {
            Some(rest) => (true, rest),
            None => (false, &arg[1..]),
        };
        if name.is_empty() {
            // "-" / "--": end-of-options markers handled by the short
            // option parser (shell.c:908-911).
            break;
        }
        if !LONG_OPTIONS.contains(&name) {
            if long_form {
                // shell.c:874-881: an unknown long option is a usage error:
                // "%s: invalid option", the usage block on stderr, exit 2.
                eprintln!("{startup_error_name}: {arg}: invalid option");
                show_shell_usage(startup_error_name);
                return (index, Some(2));
            }
            // shell.c:882: a single-dash non-table name may still be a
            // short flag cluster; leave it to parse_shell_options.
            break;
        }
        if LONG_OPTIONS_WITH_VALUE.contains(&name) {
            // shell.c:863-867: a Charp option without a following argv is a
            // usage error; report_error names the option WITHOUT dashes.
            let Some(value) = args.get(index + 1) else {
                eprintln!("{startup_error_name}: {name}: option requires an argument");
                return (index, Some(2));
            };
            state.init_file = Some(value.clone());
            index += 2;
            continue;
        }
        match name {
            "help" => {
                // Issue #585: the help surface forks on the invocation name,
                // exactly like GNU keys `--help` off argv[0] (shell.c:477-482
                // show_shell_usage(stdout, 1)). Under a bash/sh invocation
                // name the GNU usage contract prints (rc 0, stdout); under
                // any other name the product help stays byte-identical.
                match rubash::usage::invocation_help_name(argv0) {
                    Some(shell_name) => rubash::usage::show_shell_help(
                        &shell_name,
                        executor.get_env("BASH_VERSION"),
                    ),
                    None => print_usage(),
                }
                return (index, Some(0));
            }
            "version" => {
                // GNU show_shell_version (version.c:88-104) — printed from
                // `rubash::usage` since the #585 host-half move, so the niu
                // launcher answers `bash --version` with the same bytes.
                rubash::usage::show_shell_version(executor.get_env("BASH_VERSION"));
                return (index, Some(0));
            }
            "login" => {
                OWN_LOGIN_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
                executor.mark_login_shell();
            }
            "posix" => {
                // GNU shell.c:566-572: --posix runs sv_strict_posix (the
                // posix_vars walk) — carried by set::set_shell_option.
                executor.set_shell_option("posix", true);
            }
            "restricted" => {
                executor.set_shell_option("restricted", true);
            }
            "verbose" => {
                executor.set_shell_option("verbose", true);
            }
            "pretty-print" => {
                state.pretty_print = true;
            }
            "dump-strings" => {
                state.dump_strings = true;
            }
            "dump-po-strings" => {
                // GNU shell.c:506-507: --dump-po-strings implies
                // dump_translatable_strings, rendered in PO format
                // (locale.c mk_msgstr).
                state.dump_strings = true;
                state.dump_po = true;
            }
            "noediting" => {
                // shell.c:269 --noediting sets no_line_editing=1: both
                // editing modes report off (`[[ -o emacs ]]` /
                // `[[ -o vi ]]`, builtins/set.def:446-449) and the REPL
                // reads plain lines.
                executor.set_env("__RUBASH_NO_EDITING", "1");
            }
            // GNU shell.c:255: --debug writes the `debugging` variable that
            // NO code in bash ever reads — a write-only fossil, so the flag
            // carries zero observable GNU behavior to conflict with. niu
            // extension: --debug arms extdebug from the first command, the
            // DEBUG-trap substrate a script debugger needs when it cannot
            // edit the script (the same gate predicate rubash#497's native
            // debugger builds on; that work upgrades this meaning in place).
            "debug" => {
                executor.set_shopt_option("extdebug", true);
                // rubash#3909: startup arming — see the -O arm above.
                executor.mark_bash_argv_initialized();
            }
            // GNU shell.c:257: --debugger sets debugging_mode; the bashdb
            // starter runs at startup (start_debugger, shell.c:764/:795).
            "debugger" => {
                executor.set_env("__RUBASH_DEBUGGER_MODE", "1");
            }
            "noprofile" => {
                executor.set_env("__RUBASH_NO_PROFILE", "1");
            }
            "norc" => {
                executor.set_env("__RUBASH_NO_RC", "1");
            }
            _ => {}
        }
        index += 1;
    }
    (index, None)
}

/// show_shell_usage (shell.c:2056-2103) with extra=0: the usage block the
/// option parser writes to stderr. GNU renders it with the invoked shell
/// name (shell.c:2084-2088 `shell_name`), which the upstream suites
/// normalize (sed) to the canonical name; under the canonical `bash`
/// invocation these bytes are unchanged. rubash#3254: the name is the
/// startup diagnostic name — except an empty argv[0] rescues to PROGRAM
/// here, because set_shell_name rebinds an empty `shell_name` to
/// `"bash"` while `dollar_vars[0]` stays empty (#3355), so the usage
/// block prints `bash` where the diagnostic line itself prints an empty
/// name.
pub(super) fn show_shell_usage(startup_error_name: &str) {
    // The usage name is the shell_name face, not the $0 face: empty
    // means "bash" here (see the doc comment above).
    let usage_name = if startup_error_name.is_empty() {
        "bash"
    } else {
        startup_error_name
    };
    eprint!(
        "{usage_name} [GNU long option] [option] ...
{usage_name} [GNU long option] [option] script-file ...
"
    );
    eprintln!("GNU long options:");
    for name in LONG_OPTIONS {
        eprintln!("	--{name}");
    }
    eprintln!("Shell options:");
    eprintln!("	-ilrsD or -c command or -O shopt_option		(invocation only)");
    eprintln!("	-abefhkmnptuvxBCEHPT or -o option");
}

// `invocation_help_name` and `show_shell_help` moved to `rubash::usage`
// (issue #585 host-half): the niu launcher answers `bash --help` through
// the lib so both binaries print byte-identical GNU usage.

/// Read a script operand for the --pretty-print / --dump-strings
/// drivers (the same open_shell_script exit matrix as the script-file
/// driver: ENOENT -> 127 (EX_NOTFOUND), any other open error -> 126
/// (EX_NOINPUT) — `bash -D missing` exits 127, not 1 (rubash#262)).
/// On error the diagnostic is printed here and the exit code returned.
fn read_script_operand(executor: &mut Executor, script: &str) -> Result<String, i32> {
    let path = executor.resolve_shell_path(script);
    let Ok(contents) = rubash::script_driver::read_script_bytes(&path) else {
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
        let shell_name = executor
            .get_env("__RUBASH_SHELL_NAME")
            .or_else(|| executor.get_env("BASH_ARGV0"))
            .unwrap_or("bash");
        eprintln!("{shell_name}: {script}: {message}");
        return Err(code);
    };
    Ok(contents)
}

/// pretty_print_loop (eval.c:215-253): parse the script and print each
/// command canonically (print_cmd.c) followed by one newline, then exit
/// successfully (shell.c:830-831).
pub(super) fn run_pretty_print(executor: &mut Executor, script: &str) -> i32 {
    match read_script_operand(executor, script) {
        Ok(contents) => run_pretty_print_text(executor, &contents),
        Err(code) => code,
    }
}

/// The contents-based core of [`run_pretty_print`] (pretty_print_loop,
/// eval.c:215-253), shared by the script-file form and the stdin form.
/// The loop itself lives in the library
/// (`rubash::parser::ast_print::pretty_print_input`) so hosts print
/// identically; this wrapper owns the executor-side parse-error
/// report and the exit code.
pub(super) fn run_pretty_print_text(executor: &mut Executor, contents: &str) -> i32 {
    let posix = executor.get_env("__RUBASH_POSIX_MODE") == Some("1");
    let outcome = rubash::parser::ast_print::pretty_print_input(contents, posix);
    if let Some(command) = &outcome.parse_error {
        // GNU eval.c:215-253 pretty_print_loop: read_command's parse
        // error longjmps to top_level — yyerror's stderr diagnostic
        // already fired, commands parsed before the error have printed,
        // nothing after it does, and the loop returns
        // EXECUTION_FAILURE.
        executor.report_pretty_print_parse_error(command);
        print!("{}", outcome.output);
        let _ = io::stdout().flush();
        return 1;
    }
    print!("{}", outcome.output);
    0
}

/// -D / --dump-strings over a script file (shell.c:506-510,
/// locale.c:550): dump the file's locale strings and exit; the script
/// never executes (rubash#1977).
pub(super) fn run_dump_strings(executor: &mut Executor, script: &str, po: bool) -> i32 {
    match read_script_operand(executor, script) {
        Ok(contents) => {
            dump_strings_text(&contents, po, script);
            0
        }
        Err(code) => code,
    }
}

/// The text-based core of the dump drivers, shared by the script-file,
/// -c and stdin forms: collect the locale strings through the library
/// entry (`rubash::locale::collect_locale_strings`) and print the GNU
/// rendering.
pub(super) fn dump_strings_text(contents: &str, po: bool, source_name: &str) {
    let mut strings = Vec::new();
    rubash::locale::collect_locale_strings(contents, 1, &mut strings);
    print!(
        "{}",
        rubash::locale::render_locale_string_dump(&strings, po, source_name)
    );
    let _ = io::stdout().flush();
}
