use crate::executor::Executor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellInvocation {
    pub posix: bool,
    pub login: bool,
    pub no_profile: bool,
    pub no_rc: bool,
    /// --rcfile <file> / --init-file <file>: use this startup file instead of
    /// the default interactive startup file.
    pub rc_file: Option<String>,
    /// --noediting: do not use readline-style line editing in the REPL.
    pub no_editing: bool,
    /// -i: force an interactive shell even when stdin is not a terminal.
    pub interactive: bool,
    /// -D / --dump-strings / --dump-po-strings: print locale strings ($"...")
    /// and exit instead of executing.
    pub dump_strings: bool,
    /// --dump-po-strings selects GNU gettext PO output format.
    pub dump_po: bool,
    /// --pretty-print: parse input and print it back in normalized form.
    pub pretty_print: bool,
    /// --debug: GNU shell.c:255 sets the vestigial `debugging` variable.
    /// The native debugger owns this name since PLAN row 11
    /// (rubash#497; debugger design section 2): in the rubash
    /// binary, the script-operand form dispatches to the
    /// interactive frontend in main.rs's leading-option scan,
    /// before this parser runs. The forms that reach this parser
    /// (-c, -s, interactive) keep the recorded-flag behavior plus
    /// the extdebug arming main.rs applies for them — the
    /// debugger implies the gate internally on its own path and
    /// never flips the user's extdebug observably.
    pub debug: bool,
    /// --debugger: GNU parity (shell.c:257 sets debugging_mode). The flag
    /// itself never touches extdebug — startup runs the bashdb starter file
    /// (main.rs start_debugger) and clears the mode when it is missing
    /// (shell.c:1547-1566).
    pub debugger: bool,
    /// --dap: the native debugger's protocol frontend (1.5.0
    /// debugger design section 13; PLAN row 10) — the same debug
    /// session `--debug` will front, over DAP. This is an engine
    /// meta flag, not a GNU option: it is recorded here so a
    /// host can dispatch on it before running anything (the
    /// adapter owns its executor and the process stdio, so
    /// `apply` deliberately takes no DAP action). The rubash
    /// binary dispatches in main.rs's leading-option scan,
    /// before the GNU parser, so the GNU long-option contract is
    /// untouched.
    pub dap: bool,
    pub command: Option<String>,
    pub command_name: Option<String>,
    pub positional_params: Vec<String>,
    pub script: Option<String>,
    pub read_stdin: bool,
    /// `-o`/`+o` with no following option word (GNU shell.c:931-938): the
    /// argument-less form is the LIST request, not a usage error. `Some(false)`
    /// is the `-o` name/state table, `Some(true)` the `+o` recreate list; the
    /// listing is emitted by `apply_to_executor_before_startup` so every host
    /// that applies the invocation gets the same output. `None` means a normal
    /// `-o <name>` / `+o <name>` pair (recorded in `shell_flags`).
    pub list_shell_options: Option<bool>,
    /// `-O`/`+O` with no following option word (rubash#780): the sibling of
    /// `list_shell_options`, routed by GNU shell.c to the shopt table.
    /// `Some(false)` is the `-O` name/state table (the `shopt` bytes),
    /// `Some(true)` the `+O` `shopt -s|-u name` recreate list (the `shopt -p`
    /// bytes). `None` means a normal `-O <name>` / `+O <name>` pair.
    pub list_shopt_options: Option<bool>,
    pub restricted: bool,
    pub shell_flags: Vec<(String, bool)>,
    pub shopt_flags: Vec<(String, bool)>,
}

impl ShellInvocation {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        // GNU shell.c parse_shell_options walks the leading option words and
        // treats each `-`/`+` word as a cluster of single-letter flags. Most
        // letters are boolean flags, but `o` and `O` consume the NEXT argv
        // word as their value — never the rest of the cluster (shell.c:931-
        // 958; empirical GNU 5.3.0: `-eo pipefail` == `-e -o pipefail`,
        // while `-eopipefail` takes `-c` as the option name and fails).
        // Normalize each cluster into the token shapes the loop below
        // consumes: one `-<letter>` / `+<letter>` per flag, with `-o`/`-O`
        // immediately followed by the argv word they take. Long options
        // (`--rcfile`) and the first non-option word are copied verbatim.
        let mut expanded = Vec::with_capacity(args.len());
        let mut i = 0usize;
        while i < args.len() {
            let arg = args[i].as_str();
            if arg == "-" || arg == "--" {
                // End of options (shell.c:905-911): the rest is the operand.
                expanded.extend(args[i..].iter().cloned());
                break;
            }
            if arg.starts_with("--") {
                // shell.c:839-892 parse_long_options: a long option whose
                // table entry carries a value (`--rcfile`/`--init-file`,
                // the Charp arm at shell.c:867-872) consumes the NEXT argv
                // word inside the long-option walk (`argv[++arg_index]`)
                // and the walk CONTINUES (arg_index++ at :891) — the value
                // word never ends the option run, so the short-option pass
                // behind it (shell.c:899's first-operand rule belongs to
                // parse_shell_options, which only ever sees the remaining
                // words) still parses words like `-ic`. `--rcfile=value`
                // is not GNU syntax (parse_long_options STREQs the whole
                // word), so only the separate-word form consumes a value.
                let name = &arg[2..];
                if crate::usage::LONG_OPTIONS_WITH_VALUE.contains(&name) {
                    expanded.push(arg.to_string());
                    if let Some(value) = args.get(i + 1) {
                        expanded.push(value.clone());
                        i += 2;
                    } else {
                        // Missing value: push the word alone; the loop
                        // below reports `option requires an argument`.
                        i += 1;
                    }
                    continue;
                }
                expanded.push(arg.to_string());
                i += 1;
                continue;
            }
            // A word that does not begin with `-`/`+` ends the option run
            // (shell.c:899): copy it and everything after it untouched.
            let Some(sign) = arg.chars().next().filter(|c| *c == '-' || *c == '+') else {
                expanded.extend(args[i..].iter().cloned());
                break;
            };
            let letters: Vec<char> = arg[1..].chars().collect();
            if letters.is_empty() {
                expanded.push(arg.to_string());
                i += 1;
                continue;
            }
            // A lone `-o`/`-O` takes the next argv word directly; a cluster
            // that includes `o`/`O` takes the following words in turn. Only
            // clusters made entirely of accepted letters are expanded — a
            // cluster with an unknown letter is left for the loop below to
            // report as GNU's invalid option.
            let lone_value_option = letters.len() == 1 && (letters[0] == 'o' || letters[0] == 'O');
            let known_cluster = letters.len() > 1
                && letters
                    .iter()
                    .all(|flag| crate::usage::is_short_option_letter(*flag));
            if lone_value_option || known_cluster {
                let mut next_value = i + 1;
                for &flag in &letters {
                    if flag == 'o' || flag == 'O' {
                        expanded.push(format!("{sign}{flag}"));
                        if let Some(value) = args.get(next_value) {
                            expanded.push(value.clone());
                            next_value += 1;
                        }
                    } else if flag == 'c' {
                        expanded.push("-c".to_string());
                    } else if flag == 's' {
                        expanded.push("-s".to_string());
                    } else if flag == 'l' {
                        expanded.push("-l".to_string());
                    } else if flag == 'i' {
                        expanded.push("-i".to_string());
                    } else if flag == 'D' {
                        expanded.push("-D".to_string());
                    } else {
                        expanded.push(format!("{sign}{flag}"));
                    }
                }
                i = next_value;
                continue;
            }
            expanded.push(arg.to_string());
            i += 1;
        }

        let mut out = Self {
            posix: false,
            login: false,
            no_profile: false,
            no_rc: false,
            rc_file: None,
            no_editing: false,
            interactive: false,
            dump_strings: false,
            dump_po: false,
            pretty_print: false,
            debug: false,
            debugger: false,
            dap: false,
            command: None,
            command_name: None,
            positional_params: Vec::new(),
            script: None,
            read_stdin: false,
            list_shell_options: None,
            list_shopt_options: None,
            restricted: false,
            shell_flags: Vec::new(),
            shopt_flags: Vec::new(),
        };
        let mut i = 0usize;
        while i < expanded.len() {
            let arg = expanded[i].as_str();
            match arg {
                "-c" => {
                    i += 1;
                    while let Some(next) = parse_post_c_option(&expanded, i, &mut out)? {
                        i = next;
                    }
                    let command = expanded
                        .get(i)
                        .ok_or_else(|| "-c: option requires an argument".to_string())?;
                    out.command = Some(command.clone());
                    if let Some(name) = expanded.get(i + 1) {
                        out.command_name = Some(name.clone());
                        out.positional_params = expanded[i + 2..].to_vec();
                    }
                    return Ok(out);
                }
                "-s" => {
                    out.read_stdin = true;
                    out.positional_params = expanded[i + 1..].to_vec();
                    return Ok(out);
                }
                "-i" => {
                    out.interactive = true;
                    i += 1;
                }
                "-D" | "+D" => {
                    // GNU shell.c:960-964: case 'D' fires for either
                    // sign — `bash +D` dumps exactly like `-D`
                    // (oracle-probed on 5.3.20; the rubash binary's own
                    // loop has had both arms since rubash#1977, this
                    // shared parser only had the minus form, so a niu
                    // `+D` was swallowed and the script executed).
                    out.dump_strings = true;
                    i += 1;
                }
                "--posix" => {
                    out.posix = true;
                    i += 1;
                }
                "--login" | "-l" => {
                    out.login = true;
                    i += 1;
                }
                "--noprofile" => {
                    out.no_profile = true;
                    i += 1;
                }
                "--norc" => {
                    out.no_rc = true;
                    i += 1;
                }
                "--rcfile" | "--init-file" => {
                    let file = expanded
                        .get(i + 1)
                        .ok_or_else(|| format!("{arg}: option requires an argument"))?;
                    out.rc_file = Some(file.clone());
                    i += 2;
                }
                "--noediting" => {
                    out.no_editing = true;
                    i += 1;
                }
                "--dump-strings" => {
                    out.dump_strings = true;
                    i += 1;
                }
                "--dump-po-strings" => {
                    out.dump_strings = true;
                    out.dump_po = true;
                    i += 1;
                }
                "--pretty-print" => {
                    out.pretty_print = true;
                    i += 1;
                }
                "--debug" => {
                    out.debug = true;
                    i += 1;
                }
                "--debugger" => {
                    out.debugger = true;
                    i += 1;
                }
                "--dap" => {
                    out.dap = true;
                    i += 1;
                }
                "--restricted" => {
                    out.restricted = true;
                    i += 1;
                }
                "--verbose" => {
                    out.shell_flags.push(("verbose".to_string(), true));
                    i += 1;
                }
                "-o" | "+o" => {
                    match expanded.get(i + 1) {
                        Some(name) => {
                            out.shell_flags.push((name.clone(), arg == "-o"));
                            i += 2;
                        }
                        // GNU shell.c:933-938: `-o`/`+o` with no following
                        // argv word is the LIST form (list_minus_o_opts),
                        // not a usage error. Parsing continues; the table is
                        // emitted while options are applied (see
                        // apply_to_executor_before_startup).
                        None => {
                            out.list_shell_options = Some(arg == "+o");
                            i += 1;
                        }
                    }
                }
                "-O" | "+O" => {
                    match expanded.get(i + 1) {
                        Some(name) => {
                            out.shopt_flags.push((name.clone(), arg == "-O"));
                            i += 2;
                        }
                        // rubash#780: the `-o` sibling above — GNU shell.c
                        // routes an argument-less `-O`/`+O` to the shopt
                        // table (`-O` name/state, `+O` the recreate list)
                        // instead of a usage error. Parsing continues; the
                        // table is emitted while options are applied.
                        None => {
                            out.list_shopt_options = Some(arg == "+O");
                            i += 1;
                        }
                    }
                }
                "-" | "--" => {
                    // GNU shell.c:905-911: a lone `-' or `--' ends option
                    // parsing (next_arg returned). A following word is the
                    // script file; with none the shell reads standard input
                    // (shell.c:780-786 read_from_stdin) — the previous
                    // `--: option requires a script` rejection diverged from
                    // `bash --` on stdin. Positional parameters start after
                    // the script name.
                    i += 1;
                    match expanded.get(i) {
                        Some(script) => {
                            out.script = Some(script.clone());
                            out.positional_params = expanded[i + 1..].to_vec();
                        }
                        None => out.read_stdin = true,
                    }
                    return Ok(out);
                }
                option if option.starts_with('-') || option.starts_with('+') => {
                    let enabled = option.starts_with('-');
                    let flags = &option[1..];
                    if flags.is_empty() || flags.contains('o') {
                        return Err(format!("{option}: invalid option"));
                    }
                    for flag in flags.chars() {
                        match flag {
                            'i' => {
                                out.interactive = enabled;
                                continue;
                            }
                            'D' => {
                                out.dump_strings = enabled;
                                continue;
                            }
                            'r' => {
                                if out.restricted && !enabled {
                                    return Err(format!("{option}: invalid option"));
                                }
                                out.restricted = enabled;
                                continue;
                            }
                            _ => {}
                        }
                        let name = cli_flag_name(flag)
                            .ok_or_else(|| format!("{option}: invalid option"))?;
                        if name == "posix" {
                            out.posix = enabled;
                        }
                        out.shell_flags.push((name.to_string(), enabled));
                    }
                    i += 1;
                }
                script => {
                    out.script = Some(script.to_string());
                    out.positional_params = expanded[i + 1..].to_vec();
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// Apply invocation options when startup files have already run, or when
    /// the host does not run startup files. Hosts with startup files must use
    /// `apply_to_executor_before_startup`, run startup, then `finish_startup`.
    pub fn apply_to_executor(&self, executor: &mut Executor) -> Result<(), String> {
        self.apply_to_executor_before_startup(executor)?;
        self.finish_startup(executor);
        Ok(())
    }

    /// Apply options without activating invocation restrictions during startup.
    /// GNU shell.c:679-744 main saves -r across run_startup_files and activates
    /// it afterward through maybe_make_restricted (shell.c:1278).
    pub fn apply_to_executor_before_startup(&self, executor: &mut Executor) -> Result<(), String> {
        if self.interactive {
            executor.set_shopt_option("expand_aliases", true);
        }
        // shell.c:497-503: --login/-l flips LOGIN_SHELL so the `logout`
        // builtin and exit path see a login shell. GNU also reports the
        // login_shell shopt as on (frameworks probe `shopt -q
        // login_shell`); mark_login_shell keeps shopt and carrier together.
        if self.login {
            executor.mark_login_shell();
        }
        for (name, enabled) in &self.shell_flags {
            if !executor.is_shell_option(name) {
                return Err(format!("{name}: invalid shell option name"));
            }
            // posix flips (with the set_posix_mode walk and the
            // __RUBASH_POSIX_MODE sync) live in set::set_shell_option.
            executor.set_shell_option(name, *enabled);
        }
        if let Some(_recreate) = self.list_shell_options {
            // GNU shell.c:933-938: `-o`/`+o` with no operand printed the
            // set -o table during option parsing (options.c
            // print_all_shell_options) and parsing continued. The shell
            // flags parsed before the request are already applied above, so
            // the table renders their live state exactly as GNU's
            // left-to-right walk does; `+o` selects the recreate list.
            let _ = self.write_shell_options_listing(executor, &mut std::io::stdout());
        }
        for (name, enabled) in &self.shopt_flags {
            if !executor.set_shopt_option(name, *enabled) {
                return Err(format!("{name}: invalid shell option name"));
            }
            // rubash#3909: startup arming of extdebug sets
            // bash_argv_initialized before any positional binding
            // (shell.c:576 run_shopt_alist) — see
            // mark_bash_argv_initialized.
            if name.as_str() == "extdebug" && *enabled {
                executor.mark_bash_argv_initialized();
            }
        }
        if let Some(_recreate) = self.list_shopt_options {
            // rubash#780: the `-o` sibling. The `-O`/`+O` pairs parsed
            // before the argument-less request are applied just above, so
            // the table renders their live state exactly as GNU's
            // left-to-right walk does; `+O` selects the recreate list
            // (`shopt -s|-u name`).
            let _ = self.write_shopt_options_listing(executor, &mut std::io::stdout());
        }
        if self.interactive {
            // rubash#2948 face C: GNU runs initialize_job_control at
            // startup for interactive shells (shell.c:1969, before
            // run_startup_files), and jobs.c:4869 makes the monitor
            // letter its result. A library one-shot form (a host's
            // `-i -c` / `-i script` route) reaches no other
            // establishment site — the binary's apply_startup_job_
            // control is main.rs-only and the stdin reader never runs
            // — so the establishment belongs to the invocation
            // application itself: every host that applies an
            // interactive invocation gets it. It runs AFTER the flag
            // applications above on purpose: the funnel's decision
            // overrides the raw -m/+m transports exactly as
            // initialize_job_control overrides jobs_m_flag, and
            // because this face is the before-startup phase, a
            // startup file's `set ±m` still wins afterward.
            crate::script_driver::establish_interactive_job_control(executor);
        }
        // niu extension (GNU shell.c:255's `debugging` variable is
        // write-only in bash — nothing reads it — so the name carries no
        // observable GNU behavior to conflict with): --debug arms extdebug
        // from the first command, the DEBUG-trap substrate a script
        // debugger needs when it cannot edit the script. rubash#497's
        // native debugger builds on the same gate predicate and upgrades
        // this meaning in place.
        if self.debug {
            executor.set_shopt_option("extdebug", true);
            // rubash#3909: startup arming — see
            // mark_bash_argv_initialized.
            executor.mark_bash_argv_initialized();
        }
        if self.debugger {
            // GNU shell.c:257: --debugger sets debugging_mode only; the
            // bashdb starter file runs at startup (main.rs start_debugger)
            // and a missing starter clears the mode (shell.c:1547-1566).
            // The flag itself never touches extdebug.
            executor.set_env("__RUBASH_DEBUGGER_MODE", "1");
        }
        if self.posix {
            executor.set_shell_option("posix", true);
        }
        if let Some(name) = &self.command_name {
            // GNU shell.c:523-528: the operand after the -c command string
            // becomes dollar_vars[0]; BASH_ARGV0 mirrors it (variables.c).
            // Hosts like niu pre-seed BASH_ARGV0 with their own name, so the
            // explicit operand must overwrite it or `$0` keeps the host name.
            // rubash#3105: the operand is host-supplied RAW data seeding a
            // shell-visible variable — entry-encode it (the reader-name
            // carrier keeps the raw spelling).
            executor.set_env("__RUBASH_SCRIPT_NAME", name);
            executor.set_env(
                "BASH_ARGV0",
                &crate::executor::substitution_metadata::entry_encode_value_text(name),
            );
        } else if self.command.is_some() && executor.get_env("__RUBASH_SCRIPT_NAME").is_none() {
            // GNU error.c:88-120 get_name_for_error: a `-c` string's
            // BASH_SOURCE[0] is empty, so diagnostics report
            // dollar_vars[0] — the invocation name verbatim. Mirror
            // main.rs's twin site (rubash#2714, #3355): seed the
            // reader-name carrier from the BASH_ARGV0 the host
            // pre-seeded with its own name, NOT the literal "bash"
            // this used to plant (rubash#3255) — a host (niu-class)
            // driving `-c` under a renamed argv[0] otherwise gets its
            // diagnostics named "bash". A present-but-empty $0 stays
            // empty (get_name_for_error stops at dollar_vars[0]
            // itself), so it leaves the carrier unset; only the
            // no-carrier-at-all case (library host / argc==0) takes
            // PROGRAM. Internal respawns (coproc / async `&` children)
            // carry the parent's script name through init.rs — GNU's
            // forked subshell keeps $0, so do not clobber it here.
            // Owned copy: get_env borrows the executor, set_env needs
            // it mutably.
            let invocation_name: Option<String> =
                executor.get_env("BASH_ARGV0").map(str::to_string);
            match invocation_name.as_deref() {
                Some(value) if !value.is_empty() => {
                    executor.set_env("__RUBASH_SCRIPT_NAME", value);
                }
                Some(_) => {}
                None => {
                    executor.set_env("__RUBASH_SCRIPT_NAME", "bash");
                }
            }
        }
        if self.command.is_some() {
            executor.set_env("__RUBASH_IS_C", "1");
        }
        if self.read_stdin {
            // rubash#591: flags.c:294-306 which_set_flags shows `s` in `$-`
            // while GNU's read_from_stdin (shell.c:301) is set, and
            // shell.c:928 records the explicit -s at option-parse time. The
            // engine's own drivers arm the marker inside run_stdin_script /
            // run_interactive_stdin; a library host (niu) drives the stdin
            // script through its own reader after this shared invocation
            // surface, so the marker must be armed here too — an explicit
            // -s keeps the `s` in `$-` whatever driver serves the input.
            // Like the C global it never reaches child processes (the
            // `__RUBASH_` env filter).
            executor.set_env(crate::script_driver::READ_STDIN_MARKER, "1");
        }
        // rubash#2032: an internal respawn's birth seed carries the
        // fork-inherited positional window (Executor::new consumed
        // POSITIONAL_PARAMS_TRANSPORT); the respawn argv is just
        // `-c source`, so this invocation's empty parameter list must
        // not clear the seed. An invocation that DOES carry parameters
        // wins verbatim, as before.
        if !self.positional_params.is_empty() || executor.positional_params().is_empty() {
            // rubash#3105: `positional_params` carries host-supplied
            // RAW argv — entry-encode each value at this boundary.
            // The shared setter stays unencoded: its other callers
            // (the `set` builtin, function calls, source args) hand
            // it cooked shell words.
            executor.set_positional_params(
                self.positional_params
                    .iter()
                    .map(|value| {
                        crate::executor::substitution_metadata::entry_encode_value_text(value)
                    })
                    .collect(),
            );
            // rubash#3909: bind_args latch (shell.c:1504-1529) —
            // inside the guard on purpose: the #2032 respawn-seed
            // case (empty invocation params, non-empty executor
            // window) binds nothing here, so the inherited seed
            // window must not be latched.
            executor.latch_bash_argv_after_startup_bind();
        }
        Ok(())
    }

    /// Activate invocation restrictions after the host finishes startup files.
    pub fn finish_startup(&self, executor: &mut Executor) {
        if self.restricted {
            executor.set_shell_option("restricted", true);
        }
    }

    /// GNU shell.c:933-938 (`list_minus_o_opts`): write the argument-less
    /// `-o`/`+o` listing. `-o` renders the `name\tstate` table, `+o` the
    /// `set +o name` / `set -o name` recreate list (options.c
    /// print_all_shell_options; the same bytes the engine's `set -o`
    /// builtin prints). A no-op when the invocation used `-o <name>`
    /// (`shell_flags`) rather than the list form, so hosts may call it
    /// unconditionally. Exposed as a writer method so the exact output is
    /// testable without capturing the process stdout.
    pub fn write_shell_options_listing<W: std::io::Write>(
        &self,
        executor: &Executor,
        out: &mut W,
    ) -> std::io::Result<()> {
        if let Some(recreate) = self.list_shell_options {
            executor.print_shell_options_listing(recreate, out)?;
        }
        Ok(())
    }

    /// rubash#780: the argument-less `-O`/`+O` listing (the `-o` sibling in
    /// `write_shell_options_listing`). `-O` renders the `name\tstate` shopt
    /// table, `+O` the `shopt -s|-u name` recreate list. A no-op when the
    /// invocation used `-O <name>` (`shopt_flags`) rather than the list form.
    pub fn write_shopt_options_listing<W: std::io::Write>(
        &self,
        executor: &Executor,
        out: &mut W,
    ) -> std::io::Result<()> {
        if let Some(recreate) = self.list_shopt_options {
            executor.print_shopt_options_listing(recreate, out)?;
        }
        Ok(())
    }
}

/// GNU shell.c:722 run_startup_files -> run_login_profile_files
/// (shell.c:1836-1880): a login shell sources /etc/profile and then the
/// FIRST EXISTING of ~/.bash_profile, ~/.bash_login, ~/.profile. A missing
/// candidate is skipped silently (open_startup_file's failed fopen is not
/// an error). `exists` is injected so the fallback order is unit-testable
/// on every host.
pub fn login_profile_files(home: &str, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files = Vec::new();
    let system_profile = "/etc/profile";
    if exists(system_profile) {
        files.push(system_profile.to_string());
    }
    for name in [".bash_profile", ".bash_login", ".profile"] {
        let candidate = format!("{home}/{name}");
        if exists(&candidate) {
            files.push(candidate);
            break;
        }
    }
    files
}

/// GNU shell.c:1235-1236 (the non-login interactive branch of
/// run_startup_files) calls execute_bashrc_file (shell.c:1130-1141),
/// which sources the personal rc only: the system rc (SYS_BASHRC,
/// /etc/bash.bashrc) is read solely under `#ifdef SYS_BASHRC`, and the
/// baseline build leaves it undefined (vendored config-top.h:95 has
/// the define commented out), so no system rc ever runs. rubash used
/// to prepend /etc/bash.bashrc unconditionally (Debian's patched-bash
/// shape); on a Debian/Ubuntu host that file assigns PS1
/// unconditionally, clobbering the environment-imported PS1 GNU
/// honors for interactive shells (variables.c initialize_shell_
/// variables + shell.c:660-672: imported, unbound only when
/// non-interactive) — rubash#2536. The chain is therefore the
/// personal rc — or `rc_override` (--rcfile/--init-file) in its
/// place. `exists` is injected for host-independent tests. Login
/// shells never take this branch: the profile chain replaces
/// it entirely (shell.c:1833 `if (login_shell) ... else if (interactive)`).
///
/// rubash#1158 (owner decision, FALLBACK-ONLY): the personal-rc slot is
/// ~/.niubashrc when it exists, else the migration-path ~/.bashrc — never
/// both. One config file per session keeps a single blast radius, a single
/// startup cost, and zero implicit stacking: a user who wants the bash
/// layer under niu writes `source ~/.bashrc` in ~/.niubashrc — explicit,
/// visible, theirs (the same shape as bash's own .bash_profile → .bashrc
/// chain, which is also a hand-written line in a user-owned file). GNU
/// sources no .niubashrc, so a bash-only home stays byte-identical to GNU
/// through the fallback. `--rcfile` keeps GNU's replacement semantics for
/// the WHOLE personal-rc slot (shell.c bashrc_file): it suppresses both
/// candidates.
pub fn nonlogin_interactive_files(
    home: &str,
    rc_override: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut files = Vec::new();
    // No system-rc slot: SYS_BASHRC is undefined in the baseline
    // build (see the doc comment above), so /etc/bash.bashrc is
    // never sourced, however present it is on the host.
    match rc_override {
        Some(rc) => files.push(rc.to_string()),
        None => {
            let niubashrc = format!("{home}/.niubashrc");
            if exists(&niubashrc) {
                files.push(niubashrc);
            } else {
                let bashrc = format!("{home}/.bashrc");
                if exists(&bashrc) {
                    files.push(bashrc);
                }
            }
        }
    }
    files
}

/// GNU shell.c run_startup_files / maybe_execute_env_file: a
/// NON-interactive shell (login or not) sources the file named by
/// $BASH_ENV, after expanding the value (tilde + parameter + command +
/// arithmetic expansion, expand_string_unsplit). A value that does not
/// resolve to an existing regular file is silently skipped (the
/// directory case is diagnosed separately by the caller's
/// diagnose_bash_env_directory, rubash#1146). Returns the expanded file
/// name to source, or None (rubash#1479: the standalone binary never
/// sourced it at all; only the niubash host compensated).
pub fn bash_env_file(executor: &Executor) -> Option<String> {
    expanded_env_file(executor, "BASH_ENV")
}

/// GNU shell.c:1238-1239 / 1244-1245 (run_startup_files): an
/// interactive shell invoked as `sh`, or any interactive posix-mode
/// shell, sources the file named by $ENV — the interactive twin of
/// [`bash_env_file`], through the same execute_env_file expansion
/// (shell.c:1103).
pub fn env_file(executor: &Executor) -> Option<String> {
    expanded_env_file(executor, "ENV")
}

/// GNU shell.c:1103 execute_env_file: expand the env variable's value
/// (expand_string_unsplit_to_string) and maybe_execute_file the
/// result; an unset/empty value, an empty expansion, or a name that
/// does not resolve to an existing regular file sources nothing.
fn expanded_env_file(executor: &Executor, name: &str) -> Option<String> {
    let value = executor.get_env(name)?;
    if value.is_empty() {
        return None;
    }
    let expanded = executor.expand_word(&value);
    if expanded.is_empty() {
        return None;
    }
    let path = executor.resolve_shell_path(&expanded);
    std::fs::metadata(&path)
        .is_ok_and(|meta| meta.is_file())
        .then_some(expanded)
}

/// GNU shell.c run_startup_files (shell.c:1214-1245): the env-file
/// step of startup, selected by the shell's OWN invocation mode —
/// the one decision every fresh-shell entry (the standalone binary's
/// drivers, an in-process fresh child) must agree on:
///
/// - a NON-interactive shell sources $BASH_ENV, but only when it is
///   neither in posix mode nor invoked as `sh` (shell.c:1216-1218:
///   `posixly_correct == 0 && act_like_sh == 0`); no other
///   non-interactive shell reads any env file;
/// - an interactive shell invoked as `sh` (shell.c:1238-1239) or in
///   posix mode (shell.c:1244-1245) sources $ENV instead of the rc
///   chain; a plain interactive bash sources neither env file.
///
/// `act_like_sh` is GNU's act_like_sh (shell.c set_shell_name: the
/// invocation name is exactly `sh`); `posix` is the shell's posix
/// mode at startup (POSIXLY_CORRECT import / --posix / the sh
/// binding). Returns the file to source, or None.
pub fn startup_env_file(
    executor: &Executor,
    interactive: bool,
    act_like_sh: bool,
    posix: bool,
) -> Option<String> {
    if interactive {
        if act_like_sh || posix {
            env_file(executor)
        } else {
            None
        }
    } else if act_like_sh || posix {
        None
    } else {
        bash_env_file(executor)
    }
}

fn parse_post_c_option(
    args: &[String],
    index: usize,
    out: &mut ShellInvocation,
) -> Result<Option<usize>, String> {
    let Some(arg) = args.get(index).map(String::as_str) else {
        return Ok(None);
    };
    match arg {
        "--login" | "-l" => {
            out.login = true;
            Ok(Some(index + 1))
        }
        "--posix" => {
            out.posix = true;
            Ok(Some(index + 1))
        }
        "--noprofile" => {
            out.no_profile = true;
            Ok(Some(index + 1))
        }
        "--norc" => {
            out.no_rc = true;
            Ok(Some(index + 1))
        }
        "--noediting" => {
            out.no_editing = true;
            Ok(Some(index + 1))
        }
        "--debug" => {
            out.debug = true;
            Ok(Some(index + 1))
        }
        "--dap" => {
            out.dap = true;
            Ok(Some(index + 1))
        }
        "--debugger" => {
            out.debugger = true;
            Ok(Some(index + 1))
        }
        "-o" | "+o" => {
            match args.get(index + 1) {
                Some(name) => {
                    out.shell_flags.push((name.clone(), arg == "-o"));
                    Ok(Some(index + 2))
                }
                // rubash#780 sibling: argument-less `-o`/`+o` is the list
                // request, exactly as in `ShellInvocation::parse`.
                None => {
                    out.list_shell_options = Some(arg == "+o");
                    Ok(Some(index + 1))
                }
            }
        }
        "-O" | "+O" => match args.get(index + 1) {
            Some(name) => {
                out.shopt_flags.push((name.clone(), arg == "-O"));
                Ok(Some(index + 2))
            }
            None => {
                out.list_shopt_options = Some(arg == "+O");
                Ok(Some(index + 1))
            }
        },
        option if option.starts_with('-') || option.starts_with('+') => {
            let enabled = option.starts_with('-');
            let flags = &option[1..];
            if flags.is_empty() || flags.contains('o') || flags.contains('O') {
                return Ok(None);
            }
            for flag in flags.chars() {
                match flag {
                    'i' => {
                        out.interactive = enabled;
                        continue;
                    }
                    'D' => {
                        out.dump_strings = enabled;
                        continue;
                    }
                    'r' => {
                        if out.restricted && !enabled {
                            return Err(format!("{option}: invalid option"));
                        }
                        out.restricted = enabled;
                        continue;
                    }
                    _ => {}
                }
                let name = match cli_flag_name(flag) {
                    Some(name) => name,
                    None => return Ok(None),
                };
                if name == "posix" {
                    out.posix = enabled;
                }
                out.shell_flags.push((name.to_string(), enabled));
            }
            Ok(Some(index + 1))
        }
        _ => Ok(None),
    }
}

fn cli_flag_name(flag: char) -> Option<&'static str> {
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

/// niubash#362: out-of-band transport for an over-long `-c`
/// command string.
///
/// A respawned async `&` child is re-exec'd with the WHOLE serialized script
/// (every function definition carried by the parent + the command) as its
/// `-c` argument. On Windows that string becomes part of `CreateProcessW`'s
/// lpCommandLine, which is capped at 32767 UTF-16 units, so a function-heavy
/// shell (`echo hello &` after oh-my-niu sourced a few hundred functions)
/// aborts the spawn with ERROR_FILENAME_EXCED_RANGE, surfaced as
/// "File name too long". Unix has the analogous per-argument execve cap
/// MAX_ARG_STRLEN (128 KiB). `compound_exec` (the spawn side) therefore
/// writes such a script to a temp file and names it in the child
/// environment as `__RUBASH_CMD_FILE`.
///
/// This runs at process entry, BEFORE argument parsing and before the
/// executor imports the process environment, so it splices the file's
/// contents back in as the operand following the first `-c` token — exactly
/// as if the parent had passed `-c <script>` on the command line — and
/// removes both the environment key and the temp file. Every downstream
/// semantic (`BASH_EXECUTION_STRING`, command-string mode, diagnostics,
/// `__RUBASH_IS_C`) therefore stays byte-identical to the argv path. A
/// no-op when the key is absent.
pub fn materialize_command_file(args: &mut Vec<String>) {
    let Some(path) = std::env::var_os("__RUBASH_CMD_FILE") else {
        return;
    };
    // Consume the key unconditionally so it can never leak to a grandchild
    // or into the shell's variable table, even if the read below fails.
    // rubash#4205: a startup consumer (main.rs, before any Session) —
    // the one sanctioned process-environment scrub.
    crate::executor::session_env::scrub_process_env_at_startup("__RUBASH_CMD_FILE");
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return;
    };
    // rubash#2588: a failed delete used to be silently ignored,
    // leaking the temp file (which carries the full command string).
    // Retry once, then report — the file content is already consumed,
    // so a loud leftover beats a silent one.
    if std::fs::remove_file(&path).is_err() && std::fs::remove_file(&path).is_err() {
        eprintln!(
            "rubash: warning: could not remove command temp file {}",
            path.to_string_lossy()
        );
    }
    if let Some(index) = args.iter().position(|arg| arg == "-c") {
        if index + 1 < args.len() {
            args[index + 1] = contents;
        } else {
            args.push(contents);
        }
    }
}

/// rubash#2356: environment key naming the out-of-band respawn STATE
/// file — the sibling transport of `__RUBASH_CMD_FILE` above, for
/// environment entries instead of the `-c` script.
///
/// A realized (respawned) child receives the parent's shell state
/// through its process environment: the fork-context stamp
/// (`__RUBASH_FORK_*`, rubash#2058), the positional-parameter window
/// (rubash#2032), the attribute name lists, exported values. Those
/// payloads scale with the parent's state — the per-function
/// source-span stamp grows ~34 bytes per function definition — but
/// execve caps EVERY single argv/env string at MAX_ARG_STRLEN
/// (128 KiB on Linux; CreateProcessW caps the whole command line and
/// environment block at 32767 units on Windows). A shell carrying
/// ~6000 function definitions stamped a 205 KB
/// `__RUBASH_FORK_FN_SPANS` entry and the background spawn died with
/// E2BIG ("Argument list too long") before the child ran anything,
/// even though the `-c` script itself already rode the temp-file
/// transport. GNU has no such cap because its forked child inherits
/// the variable table in memory (execute_cmd.c execute_in_subshell).
///
/// The spawn side therefore moves oversized entries (and, past an
/// aggregate budget, the largest remaining ones) into a temp file in
/// the same length-prefixed framing [`encode_respawn_state_entries`]
/// produces, and the child environment carries only this pointer.
/// `Executor::new` splices the entries back into the child's variable
/// table at import — before provenance validation and before any
/// transport consumer reads the table — and removes both the key and
/// the file, exactly the `__RUBASH_CMD_FILE` contract. The key is
/// never in the spawn-inherited whitelist, so it cannot ride onward
/// to a grandchild.
pub const RESPAWN_STATE_FILE_ENV_KEY: &str = "__RUBASH_STATE_FILE";

/// Length-prefixed framing for the respawn state file: a u32le entry
/// count, then per entry a u32le key length, a u32le value length,
/// the key bytes and the value bytes. Env values are arbitrary text
/// (newlines, `=`, leading digits), so no separator-based format can
/// round-trip them; explicit lengths can.
pub fn encode_respawn_state_entries(entries: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (key, value) in entries {
        out.extend_from_slice(&(key.len() as u32).to_le_bytes());
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(value.as_bytes());
    }
    out
}

/// Decode a respawn state file. All-or-nothing: any truncation,
/// inconsistent length or non-UTF-8 payload yields `None` and the
/// caller applies nothing — a half-restored state table is worse
/// than the (spawn-side impossible) absence of the entries.
pub fn decode_respawn_state_entries(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    fn take_u32(bytes: &[u8], pos: &mut usize) -> Option<usize> {
        let end = pos.checked_add(4)?;
        let value = u32::from_le_bytes(bytes.get(*pos..end)?.try_into().ok()?) as usize;
        *pos = end;
        Some(value)
    }
    let mut pos = 0usize;
    let count = take_u32(bytes, &mut pos)?;
    let mut entries = Vec::with_capacity(count.min(1 << 20));
    for _ in 0..count {
        let key_len = take_u32(bytes, &mut pos)?;
        let value_len = take_u32(bytes, &mut pos)?;
        let key_end = pos.checked_add(key_len)?;
        let key = std::str::from_utf8(bytes.get(pos..key_end)?)
            .ok()?
            .to_string();
        let value_end = key_end.checked_add(value_len)?;
        let value = std::str::from_utf8(bytes.get(key_end..value_end)?)
            .ok()?
            .to_string();
        pos = value_end;
        entries.push((key, value));
    }
    if pos != bytes.len() {
        return None;
    }
    Some(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combined_flags_and_command() {
        let args = vec![
            "-ne".into(),
            "-c".into(),
            "printf ok".into(),
            "demo".into(),
            "x".into(),
        ];
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert_eq!(parsed.command.as_deref(), Some("printf ok"));
        assert!(parsed.shell_flags.contains(&("noexec".into(), true)));
        assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
        assert_eq!(parsed.positional_params, vec!["x"]);
    }

    /// shell.c:839-892 parse_long_options consumes a value-taking long
    /// option's NEXT argv word inside its own walk, so the words behind
    /// the value still parse as options — `bash --rcfile f -ic 'cmd'`
    /// is GNU-valid (verified WSL GNU 5.3.20: rc sourced, `$-` himBHc).
    /// The normalizer used to treat the value word as the first operand
    /// (shell.c:899's rule, which belongs to the SHORT pass) and left
    /// `-ic` unexpanded, so the loop reported `-ic: invalid option`.
    #[test]
    fn parses_short_cluster_after_long_option_value() {
        for args in [
            vec![
                "--rcfile".to_string(),
                "rc.sh".to_string(),
                "-ic".to_string(),
                "echo hi".to_string(),
            ],
            vec![
                "--init-file".to_string(),
                "rc.sh".to_string(),
                "-ic".to_string(),
                "echo hi".to_string(),
            ],
            vec![
                "--rcfile".to_string(),
                "rc.sh".to_string(),
                "-i".to_string(),
                "-c".to_string(),
                "echo hi".to_string(),
            ],
        ] {
            let parsed = ShellInvocation::parse(&args).unwrap();
            assert_eq!(parsed.command.as_deref(), Some("echo hi"), "{args:?}");
            assert_eq!(parsed.rc_file.as_deref(), Some("rc.sh"), "{args:?}");
            assert!(parsed.interactive, "{args:?}");
        }
    }

    /// A value-taking long option at the END of argv still reports the
    /// GNU missing-argument error (parse_long_options:867-871).
    #[test]
    fn rcfile_without_value_reports_requires_argument() {
        let error = ShellInvocation::parse(&["--rcfile".to_string()]).unwrap_err();
        assert!(
            error.contains("option requires an argument"),
            "got {error:?}"
        );
    }

    #[test]
    fn parses_combined_login_command_flags() {
        // Harnesses (ZCode snapshot probe, tmux default-shell) spawn
        // `<shell> -lc '<script>'`; GNU bash accepts the combined form.
        let args = vec!["-lc".into(), "env -0".into()];
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert_eq!(parsed.command.as_deref(), Some("env -0"));
        assert!(parsed.login);

        let interactive = ShellInvocation::parse(&["-ilc".into(), "env -0".into()]).unwrap();
        assert_eq!(interactive.command.as_deref(), Some("env -0"));
        assert!(interactive.login && interactive.interactive);
    }

    #[test]
    fn login_invocation_reports_login_shell_shopt() {
        // GNU: `bash -l -c 'shopt login_shell'` is on; frameworks probe
        // `shopt -q login_shell`. A plain invocation must leave it off.
        let login = ShellInvocation::parse(&["-l".into(), "-c".into(), "true".into()]).unwrap();
        let mut executor = crate::executor::Executor::new();
        login
            .apply_to_executor_before_startup(&mut executor)
            .unwrap();
        assert!(crate::builtins::shopt::option_enabled(
            &executor.shell_state.env_vars,
            "login_shell"
        ));

        let plain = ShellInvocation::parse(&["-c".into(), "true".into()]).unwrap();
        let mut plain_executor = crate::executor::Executor::new();
        plain
            .apply_to_executor_before_startup(&mut plain_executor)
            .unwrap();
        assert!(!crate::builtins::shopt::option_enabled(
            &plain_executor.shell_state.env_vars,
            "login_shell"
        ));
    }

    // rubash#382: GNU shell.c parse_shell_options (shell.c:931-958) lets
    // `o`/`O` in a combined option take the NEXT argv word as their value.
    // `-eo pipefail -c ...` is a common CI/Makefile invocation, so the
    // clustered form must match the separated one byte for byte.

    #[test]
    fn clustered_value_option_consumes_the_next_argv() {
        let clustered =
            ShellInvocation::parse(&["-eo".into(), "pipefail".into(), "-c".into(), "true".into()])
                .unwrap();
        let separated = ShellInvocation::parse(&[
            "-e".into(),
            "-o".into(),
            "pipefail".into(),
            "-c".into(),
            "true".into(),
        ])
        .unwrap();
        assert_eq!(clustered.shell_flags, separated.shell_flags);
        assert!(clustered.shell_flags.contains(&("errexit".into(), true)));
        assert!(clustered.shell_flags.contains(&("pipefail".into(), true)));
        assert_eq!(clustered.command.as_deref(), Some("true"));
    }

    #[test]
    fn clustered_value_option_after_other_flags_still_takes_next_argv() {
        // `-euo pipefail`: `e` and `u` are boolean, `o` takes `pipefail`.
        let parsed =
            ShellInvocation::parse(&["-euo".into(), "pipefail".into(), "-c".into(), "true".into()])
                .unwrap();
        assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
        assert!(parsed.shell_flags.contains(&("nounset".into(), true)));
        assert!(parsed.shell_flags.contains(&("pipefail".into(), true)));
        assert_eq!(parsed.command.as_deref(), Some("true"));
    }

    #[test]
    fn clustered_value_option_does_not_take_the_rest_of_the_cluster() {
        // GNU takes the next ARGV word, not the cluster tail: the letters
        // after `o` stay flags, so `-eopipefail` binds the following `-c`
        // as the option name (and later fails) rather than setting
        // pipefail. Pin the flag scanning shape.
        let parsed =
            ShellInvocation::parse(&["-eop".into(), "pipefail".into(), "-c".into(), "true".into()])
                .unwrap();
        // `p` is `privileged` (a flag), and the option name is `pipefail`
        // from the next argv — the letters after `o` are not swallowed as
        // the value.
        assert!(parsed.shell_flags.contains(&("privileged".into(), true)));
        assert_eq!(
            parsed
                .shell_flags
                .iter()
                .filter(|(name, _)| name == "pipefail")
                .count(),
            1
        );
    }

    #[test]
    fn clustered_shopt_option_consumes_the_next_argv() {
        let parsed =
            ShellInvocation::parse(&["-eO".into(), "extglob".into(), "-c".into(), "true".into()])
                .unwrap();
        assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
        assert_eq!(parsed.shopt_flags, vec![("extglob".into(), true)]);
        assert_eq!(parsed.command.as_deref(), Some("true"));
    }

    #[test]
    fn clustered_plus_value_option_carries_the_sign() {
        let parsed =
            ShellInvocation::parse(&["+eo".into(), "pipefail".into(), "-c".into(), "true".into()])
                .unwrap();
        assert_eq!(
            parsed.shell_flags,
            vec![("errexit".into(), false), ("pipefail".into(), false),]
        );
        assert_eq!(parsed.command.as_deref(), Some("true"));
    }

    #[test]
    fn cluster_after_the_script_is_a_positional_parameter() {
        // GNU stops option parsing at the first non-option word: a
        // `-`-looking word after the script name is an ordinary positional,
        // not a flag cluster to expand.
        let parsed =
            ShellInvocation::parse(&["script.sh".into(), "-eo".into(), "pipefail".into()]).unwrap();
        assert_eq!(parsed.script.as_deref(), Some("script.sh"));
        assert_eq!(parsed.positional_params, vec!["-eo", "pipefail"]);
    }

    #[test]
    fn parses_compat_options_after_c_before_command_string() {
        let args = vec![
            "-c".into(),
            "-l".into(),
            "--norc".into(),
            "-e".into(),
            "printf ok".into(),
            "demo".into(),
            "x".into(),
        ];
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert!(parsed.login);
        assert!(parsed.no_rc);
        assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
        assert_eq!(parsed.command.as_deref(), Some("printf ok"));
        assert_eq!(parsed.command_name.as_deref(), Some("demo"));
        assert_eq!(parsed.positional_params, vec!["x"]);
    }

    #[test]
    fn parses_full_bash_invocation_surface() {
        let args = vec![
            "--posix".into(),
            "--norc".into(),
            "--noprofile".into(),
            "--noediting".into(),
            "-i".into(),
            "-D".into(),
            "--rcfile".into(),
            "custom.rc".into(),
            "-c".into(),
            "true".into(),
        ];
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert!(parsed.posix);
        assert!(parsed.no_rc);
        assert!(parsed.no_profile);
        assert!(parsed.no_editing);
        assert!(parsed.interactive);
        assert!(parsed.dump_strings);
        assert_eq!(parsed.rc_file.as_deref(), Some("custom.rc"));
        assert_eq!(parsed.command.as_deref(), Some("true"));
    }

    #[test]
    fn parses_dump_po_pretty_print_debugger_and_long_flags() {
        let args = vec![
            "--dump-po-strings".into(),
            "--pretty-print".into(),
            "--debugger".into(),
            "--restricted".into(),
            "--verbose".into(),
            "--init-file".into(),
            "alt.rc".into(),
        ];
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert!(parsed.dump_strings);
        assert!(parsed.dump_po);
        assert!(parsed.pretty_print);
        assert!(parsed.debugger);
        assert!(!parsed.debug);
        assert!(parsed.restricted);
        assert!(parsed.shell_flags.contains(&("verbose".into(), true)));
        assert_eq!(parsed.rc_file.as_deref(), Some("alt.rc"));
    }

    #[test]
    fn parses_plus_d_as_dump_strings() {
        // GNU shell.c:960-964: case 'D' fires for either sign
        // (oracle-probed: `bash +D script` dumps, never executes).
        let parsed = ShellInvocation::parse(&["+D".into(), "script.sh".into()]).unwrap();
        assert!(parsed.dump_strings);
        assert!(!parsed.dump_po);
        assert_eq!(parsed.script.as_deref(), Some("script.sh"));
    }

    #[test]
    fn parses_debug_and_debugger_as_distinct_flags() {
        // GNU shell.c:255-257: --debug and --debugger set different internal
        // variables; ours split the same way (debug = extdebug extension,
        // debugger = bashdb starter mode).
        let parsed = ShellInvocation::parse(&["--debug".to_string()]).unwrap();
        assert!(parsed.debug);
        assert!(!parsed.debugger);
        let both =
            ShellInvocation::parse(&["--debug".to_string(), "--debugger".to_string()]).unwrap();
        assert!(both.debug && both.debugger);
    }

    #[test]
    fn parses_combined_flags_with_interactive_and_dump() {
        let args = vec!["-iDc".into(), "printf hi".into()];
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert!(parsed.interactive);
        assert!(parsed.dump_strings);
        assert_eq!(parsed.command.as_deref(), Some("printf hi"));
    }

    #[test]
    fn maps_all_short_set_flags_to_option_names() {
        let args = vec!["-abefhkmnprtuvxBCEHPT".into(), "script.sh".into()];
        let parsed = ShellInvocation::parse(&args).unwrap();
        for name in [
            "allexport",
            "notify",
            "errexit",
            "noglob",
            "hashall",
            "keyword",
            "monitor",
            "noexec",
            "privileged",
            "onecmd",
            "nounset",
            "verbose",
            "xtrace",
            "braceexpand",
            "noclobber",
            "errtrace",
            "histexpand",
            "physical",
            "functrace",
        ] {
            assert!(
                parsed.shell_flags.contains(&(name.to_string(), true)),
                "missing set flag {name}"
            );
        }
        assert_eq!(parsed.script.as_deref(), Some("script.sh"));
        assert!(parsed.restricted);
    }

    #[test]
    fn login_profile_chain_prefers_bash_profile_then_falls_back() {
        // /etc/profile always leads (when present); the personal file is the
        // FIRST existing of bash_profile > bash_login > profile, never all.
        let set = |present: &[&str]| {
            let owned: Vec<String> = present.iter().map(|p| p.to_string()).collect();
            move |p: &str| owned.iter().any(|candidate| candidate == p)
        };
        let files = crate::invocation::login_profile_files(
            "/home/u",
            set(&[
                "/etc/profile",
                "/home/u/.bash_profile",
                "/home/u/.bash_login",
                "/home/u/.profile",
            ]),
        );
        assert_eq!(files, vec!["/etc/profile", "/home/u/.bash_profile"]);

        // Fallback order: bash_login when bash_profile is missing.
        let files = crate::invocation::login_profile_files(
            "/home/u",
            set(&["/etc/profile", "/home/u/.bash_login", "/home/u/.profile"]),
        );
        assert_eq!(files, vec!["/etc/profile", "/home/u/.bash_login"]);

        // Final fallback .profile; missing /etc/profile is silently skipped.
        let files = crate::invocation::login_profile_files("/home/u", set(&["/home/u/.profile"]));
        assert_eq!(files, vec!["/home/u/.profile"]);

        // Nothing exists: the chain is empty, not an error.
        assert!(crate::invocation::login_profile_files("/home/u", set(&[])).is_empty());
    }

    #[test]
    fn nonlogin_interactive_chain_is_personal_rc_only() {
        // rubash#2536: no system-rc slot — execute_bashrc_file reads
        // SYS_BASHRC only under #ifdef, undefined in the baseline
        // build, so an existing /etc/bash.bashrc never enters the
        // chain (its unconditional PS1 assignment used to clobber the
        // environment-imported PS1 on Debian/Ubuntu hosts).
        let set = |present: &[&str]| {
            let owned: Vec<String> = present.iter().map(|p| p.to_string()).collect();
            move |p: &str| owned.iter().any(|candidate| candidate == p)
        };
        let files = crate::invocation::nonlogin_interactive_files(
            "/home/u",
            None,
            set(&["/etc/bash.bashrc", "/home/u/.bashrc"]),
        );
        assert_eq!(files, vec!["/home/u/.bashrc"]);

        // The personal rc runs whether or not a system rc exists.
        let files = crate::invocation::nonlogin_interactive_files(
            "/home/u",
            None,
            set(&["/home/u/.bashrc"]),
        );
        assert_eq!(files, vec!["/home/u/.bashrc"]);

        // --rcfile replaces the personal rc; a present system rc
        // still contributes nothing.
        let files = crate::invocation::nonlogin_interactive_files(
            "/home/u",
            Some("custom.rc"),
            set(&["/etc/bash.bashrc"]),
        );
        assert_eq!(files, vec!["custom.rc"]);
    }

    #[test]
    fn nonlogin_interactive_personal_slot_is_fallback_only() {
        // rubash#1158 fallback-only: ~/.niubashrc owns the personal slot
        // when it exists; ~/.bashrc is the migration fallback and the two
        // NEVER stack (owner decision — one config file, one blast radius;
        // stacking stays explicit via `source ~/.bashrc` in .niubashrc).
        let set = |present: &[&str]| {
            let owned: Vec<String> = present.iter().map(|p| p.to_string()).collect();
            move |p: &str| owned.iter().any(|candidate| candidate == p)
        };
        let files = crate::invocation::nonlogin_interactive_files(
            "/home/u",
            None,
            set(&["/home/u/.bashrc", "/home/u/.niubashrc"]),
        );
        assert_eq!(files, vec!["/home/u/.niubashrc"]);

        // .niubashrc alone is a valid personal rc (existing niu users).
        let files = crate::invocation::nonlogin_interactive_files(
            "/home/u",
            None,
            set(&["/home/u/.niubashrc"]),
        );
        assert_eq!(files, vec!["/home/u/.niubashrc"]);

        // --rcfile replaces the WHOLE personal slot — neither default is
        // sourced alongside it (GNU bashrc_file semantics, #1158 design).
        let files = crate::invocation::nonlogin_interactive_files(
            "/home/u",
            Some("custom.rc"),
            set(&["/home/u/.bashrc", "/home/u/.niubashrc"]),
        );
        assert_eq!(files, vec!["custom.rc"]);
    }
}

#[cfg(test)]
mod command_file_tests {
    use super::*;
    use std::sync::Mutex;

    // These tests mutate the process environment, so they serialize among
    // themselves (the key is only ever read by materialize_command_file, so
    // no other test can observe it).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn scratch(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rubash-cmdfile-{}-{tag}.sh", std::process::id()))
    }

    #[test]
    fn materialize_command_file_splices_operand_and_consumes_keys() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let path = scratch("splice");
        std::fs::write(&path, "echo from-file\n").unwrap();
        std::env::set_var("__RUBASH_CMD_FILE", path.to_string_lossy().as_ref());

        let mut args = vec!["niu".to_string(), "-c".to_string(), String::new()];
        materialize_command_file(&mut args);

        assert_eq!(args, vec!["niu", "-c", "echo from-file\n"]);
        assert!(std::env::var_os("__RUBASH_CMD_FILE").is_none());
        assert!(
            !path.exists(),
            "the temp file must be removed after the read"
        );
    }

    #[test]
    fn materialize_command_file_is_noop_without_the_key() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        std::env::remove_var("__RUBASH_CMD_FILE");
        let mut args = vec!["niu".to_string(), "-c".to_string(), "echo hi".to_string()];
        materialize_command_file(&mut args);
        assert_eq!(args, vec!["niu", "-c", "echo hi"]);
    }

    #[test]
    fn materialize_command_file_consumes_key_when_file_is_missing() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // A stale key must never survive, and the argv operand stays as-is.
        std::env::set_var("__RUBASH_CMD_FILE", "/nonexistent/rubash-cmd-file");
        let mut args = vec!["niu".to_string(), "-c".to_string(), "echo hi".to_string()];
        materialize_command_file(&mut args);
        assert_eq!(args, vec!["niu", "-c", "echo hi"]);
        assert!(std::env::var_os("__RUBASH_CMD_FILE").is_none());
    }

    #[test]
    fn respawn_state_entries_round_trip_arbitrary_values() {
        // Values carry every separator a naive format would split on:
        // newlines, '=', NUL-adjacent control bytes short of NUL,
        // leading digits, and a payload far past MAX_ARG_STRLEN.
        let entries = vec![
            ("PLAIN".to_string(), "value".to_string()),
            ("WITH_EQUALS".to_string(), "a=b=c".to_string()),
            ("WITH_NEWLINES".to_string(), "one\ntwo\n".to_string()),
            ("EMPTY".to_string(), String::new()),
            ("9LEADING".to_string(), "12345".to_string()),
            ("HUGE".to_string(), "x".repeat(300_000)),
        ];
        let bytes = encode_respawn_state_entries(&entries);
        assert_eq!(decode_respawn_state_entries(&bytes), Some(entries));
    }

    #[test]
    fn respawn_state_entries_decode_is_all_or_nothing() {
        let entries = vec![("K".to_string(), "V".to_string())];
        let bytes = encode_respawn_state_entries(&entries);
        // Truncations at every structural boundary are rejected.
        for cut in [0, 3, 5, 9, bytes.len() - 1] {
            assert_eq!(
                decode_respawn_state_entries(&bytes[..cut]),
                None,
                "cut {cut}"
            );
        }
        // Trailing garbage is rejected.
        let mut padded = bytes.clone();
        padded.push(0);
        assert_eq!(decode_respawn_state_entries(&padded), None);
        // A corrupt length prefix is rejected.
        let mut corrupt = bytes.clone();
        corrupt[4] = 0xFF;
        assert_eq!(decode_respawn_state_entries(&corrupt), None);
        // The empty entry list is a valid file.
        assert_eq!(
            decode_respawn_state_entries(&encode_respawn_state_entries(&[])),
            Some(Vec::new())
        );
    }
}
